//! Successful MCP publications retain source degradation beside unchanged bytes.
#![cfg(feature = "mcp")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use franken_markdown::mcp::{
    DEFAULT_MAX_INPUT_BYTES, JsonValue as Json, MAX_FRAME_BYTES, base64_encode, handle_tool_call,
    parse_json, serve_stdio,
};
use franken_markdown::{
    FontAssets, HtmlOptions, PdfOptions, Profile, SvgOptions, apply_profile,
    parse_markdown_spanned_with_profile, parse_markdown_with_profile,
};

type Args = BTreeMap<String, Json>;
type Failure = (i32, String, &'static str);
static NEXT: AtomicU64 = AtomicU64::new(0);
const FORMATS: [&str; 4] = ["html", "pdf", "svg", "epub"];

fn text(value: impl Into<String>) -> Json {
    Json::String(value.into())
}

fn source_args(source: &str, profile: Option<Profile>) -> Args {
    let mut args = BTreeMap::from([("markdown".into(), text(source))]);
    if let Some(profile) = profile {
        args.insert("profile".into(), text(profile.as_str()));
    }
    args
}

fn file_args(path: &Path, format: &str) -> Args {
    BTreeMap::from([
        ("path".into(), text(path.to_string_lossy())),
        ("to".into(), text(format)),
    ])
}

fn params(name: &str, arguments: Args) -> Json {
    Json::Object(BTreeMap::from([
        ("name".into(), text(name)),
        ("arguments".into(), Json::Object(arguments)),
    ]))
}

fn call(name: &str, arguments: Args) -> Result<Json, Failure> {
    handle_tool_call(Some(&params(name, arguments)), DEFAULT_MAX_INPUT_BYTES)
}

fn array(value: &Json) -> &[Json] {
    let Json::Array(items) = value else {
        panic!("expected array");
    };
    items
}

fn content(response: &Json) -> &str {
    assert_eq!(response.get("isError"), Some(&Json::Bool(false)));
    array(response.get("content").unwrap())[0]
        .get("text")
        .and_then(Json::as_str)
        .unwrap()
}

fn assert_parser_warnings(response: &Json, source: &str, profile: Option<Profile>, expanded: bool) {
    let parsed = parse_markdown_spanned_with_profile(source, profile);
    let warnings = response.get("warnings").map(array).unwrap_or_default();
    for diagnostic in &parsed.diagnostics {
        let message = format!(
            "{} ({}source bytes {}..{})",
            diagnostic.message,
            if expanded { "expanded " } else { "" },
            diagnostic.span.start,
            diagnostic.span.end,
        );
        assert_eq!(
            warnings
                .iter()
                .filter(|warning| {
                    warning.get("code").and_then(Json::as_str) == Some(diagnostic.code)
                        && warning.get("message").and_then(Json::as_str) == Some(message.as_str())
                })
                .count(),
            1,
            "missing or duplicate source finding: {diagnostic:?}: {response:?}"
        );
    }
    let parser_codes = [
        "inline_work_limit",
        "inline_depth_limit",
        "block_depth_limit",
        "malformed_reference",
        "unclosed_fence",
    ];
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| {
                warning
                    .get("code")
                    .and_then(Json::as_str)
                    .is_some_and(|code| parser_codes.contains(&code))
            })
            .count(),
        parsed.diagnostics.len()
    );
    for warning in warnings {
        assert_eq!(warning.as_object().unwrap().len(), 2);
        assert!(warning.get("code").and_then(Json::as_str).is_some());
        assert!(warning.get("message").and_then(Json::as_str).is_some());
    }
}

fn expected_publications(
    source: &str,
    profile: Option<Profile>,
    title: Option<&str>,
) -> BTreeMap<&'static str, Vec<u8>> {
    // Compare actual payloads against the original span-free publication API.
    let document = parse_markdown_with_profile(source, profile);
    let html = HtmlOptions {
        profile,
        title: title.map(str::to_owned),
        ..HtmlOptions::default()
    };
    let pdf = PdfOptions {
        profile,
        title: title.map(str::to_owned),
        ..PdfOptions::default()
    };
    let profiled = apply_profile(&document, profile);
    BTreeMap::from([
        (
            "html",
            franken_markdown::render_html_document(&document, &html)
                .unwrap()
                .into_bytes(),
        ),
        (
            "pdf",
            franken_markdown::render_pdf_document(&document, &pdf).unwrap(),
        ),
        (
            "epub",
            franken_markdown::render_epub(&document, &html).unwrap(),
        ),
        (
            "svg",
            franken_markdown::svg::render_svg_with_resources(
                &profiled,
                &SvgOptions::default(),
                &FontAssets::default(),
                &[],
            )
            .unwrap()
            .0,
        ),
    ])
}

fn payload(format: &str, bytes: &[u8]) -> String {
    if matches!(format, "pdf" | "epub") {
        base64_encode(bytes)
    } else {
        std::str::from_utf8(bytes).unwrap().to_owned()
    }
}

fn scratch() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "fmd-mcp-render-parser-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    root
}

fn work_limited() -> String {
    format!("{}leaf{}", "[".repeat(32), "](/target)".repeat(32))
}

#[test]
fn every_source_format_keeps_parser_ranges_and_original_artifact_bytes() {
    let hostile = format!("café {}", work_limited());
    let source =
        format!("# Café\0\r\n\r\n{hostile}\r\n\r\n[good](/ok)\r\n\r\n{hostile}\r\n\r\nTail.\r\n");
    let parsed = parse_markdown_spanned_with_profile(&source, None);
    assert_eq!(parsed.diagnostics.len(), 2);
    for (diagnostic, (start, _)) in parsed
        .diagnostics
        .iter()
        .zip(source.match_indices(&hostile))
    {
        assert_eq!(diagnostic.code, "inline_work_limit");
        assert_eq!(diagnostic.span.start, start);
        assert_eq!(diagnostic.span.end, start + hostile.len());
    }
    let expected = expected_publications(&source, None, None);
    for format in FORMATS {
        let response = call(&format!("fmd.render_{format}"), source_args(&source, None)).unwrap();
        assert_eq!(content(&response), payload(format, &expected[format]));
        assert_parser_warnings(&response, &source, None, false);
    }
}

#[test]
fn parser_warnings_append_without_erasing_completed_pdf_and_svg_findings() {
    let source = "# Report\n\n[broken]:\n\n![Required chart](missing.png)\n\nTail.\n";
    let document = parse_markdown_with_profile(source, None);
    let pdf = franken_markdown::render_pdf_document_with_diagnostics(
        &document,
        &PdfOptions::default(),
        franken_markdown::PdfASettings::OFF,
        franken_markdown::PdfEmitOptions::default(),
    )
    .unwrap();
    let svg = franken_markdown::svg::render_svg_with_resources(
        &document,
        &SvgOptions::default(),
        &FontAssets::default(),
        &[],
    )
    .unwrap();
    let expected = [
        (
            "pdf",
            pdf.warnings
                .iter()
                .map(|warning| (warning.code(), warning.message()))
                .collect::<Vec<_>>(),
        ),
        (
            "svg",
            svg.2
                .iter()
                .map(|warning| (warning.code, warning.message.clone()))
                .collect(),
        ),
    ];
    for (format, expected) in expected {
        assert!(!expected.is_empty());
        let response = call(&format!("fmd.render_{format}"), source_args(source, None)).unwrap();
        let warnings = array(response.get("warnings").unwrap());
        assert_eq!(warnings.len(), expected.len() + 1);
        for (actual, (code, message)) in warnings.iter().zip(expected) {
            assert_eq!(actual.get("code").and_then(Json::as_str), Some(code));
            assert_eq!(actual.get("message"), Some(&text(message)));
        }
        assert_parser_warnings(&response, source, None, false);
    }
}

#[test]
fn file_and_paired_publications_keep_findings_after_inline_or_staged_output() {
    let root = scratch();
    let input = root.join("report.md");
    let source = "# Café\r\n\r\n[broken]:\r\n\r\nTail.\r\n";
    fs::write(&input, source).unwrap();
    let expected = expected_publications(source, None, Some("report"));
    for format in FORMATS.into_iter().chain(["both"]) {
        for save in [false, true] {
            let out = root.join(format!("result-{format}.{format}"));
            let mut arguments = file_args(&input, format);
            if save {
                arguments.insert("out".into(), text(out.to_string_lossy()));
            }
            let response = call("fmd.render_file", arguments).unwrap();
            assert_parser_warnings(&response, source, None, false);
            if save {
                for target in if format == "both" {
                    vec!["html", "pdf"]
                } else {
                    vec![format]
                } {
                    let destination = if format == "both" {
                        out.with_extension(target)
                    } else {
                        out.clone()
                    };
                    assert_eq!(fs::read(destination).unwrap(), expected[target]);
                }
            } else if format == "both" {
                let receipt = parse_json(content(&response)).unwrap();
                for output in array(receipt.get("outputs").unwrap()) {
                    let format = output.get("format").and_then(Json::as_str).unwrap();
                    assert_eq!(
                        output.get("data"),
                        Some(&text(payload(format, &expected[format])))
                    );
                    assert!(output.get("warnings").is_none());
                }
            } else {
                assert_eq!(content(&response), payload(format, &expected[format]));
            }
            assert_eq!(fs::read_to_string(&input).unwrap(), source);
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn includes_explicitly_name_expanded_coordinates_and_preserve_inputs() {
    let root = scratch();
    let input = root.join("report.md");
    let child = root.join("body.md");
    let source = "# Root\n\n{{#include body.md}}\n";
    let child_source = "[broken]:\n\nTail.\n";
    let expanded = "# Root\n\n[broken]:\n\nTail.\n";
    fs::write(&input, source).unwrap();
    fs::write(&child, child_source).unwrap();
    let mut arguments = file_args(&input, "html");
    assert!(
        call("fmd.render_file", arguments.clone())
            .unwrap()
            .get("warnings")
            .is_none()
    );
    arguments.insert("expandIncludes".into(), Json::Bool(true));
    let response = call("fmd.render_file", arguments).unwrap();
    assert_parser_warnings(&response, expanded, None, true);
    assert_eq!(
        content(&response).as_bytes(),
        expected_publications(expanded, None, Some("report"))["html"]
    );
    let warning = &array(response.get("warnings").unwrap())[0];
    assert!(
        warning
            .get("message")
            .and_then(Json::as_str)
            .unwrap()
            .contains("expanded source bytes 8..17")
    );
    assert_eq!(fs::read_to_string(&input).unwrap(), source);
    assert_eq!(fs::read_to_string(&child).unwrap(), child_source);

    // Requesting expansion alone does not change the coordinate space.
    let mut arguments = file_args(&child, "html");
    arguments.insert("expandIncludes".into(), Json::Bool(true));
    let response = call("fmd.render_file", arguments).unwrap();
    assert_parser_warnings(&response, child_source, None, false);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_grammar_and_literal_controls_do_not_invent_source_findings() {
    let source = "# Café\r\n\r\n[top]:\r\n: Definition.\r\n\r\n> [quote]:\r\n> : Definition.\r\n";
    for profile in [None, Some(Profile::GfmPlus), Some(Profile::CommonMarkGfm)] {
        let parsed = parse_markdown_spanned_with_profile(source, profile);
        assert_eq!(
            parsed.diagnostics.len(),
            if profile == Some(Profile::CommonMarkGfm) {
                2
            } else {
                0
            }
        );
        for format in FORMATS {
            let response = call(
                &format!("fmd.render_{format}"),
                source_args(source, profile),
            )
            .unwrap();
            assert_parser_warnings(&response, source, profile, false);
            if parsed.diagnostics.is_empty() {
                assert!(response.get("warnings").is_none());
            }
        }
    }
    let source = format!(
        "# Clean\n\n~~~text\n{}\n[broken]:\n~~~\n\nOrdinary text.\n",
        work_limited()
    );
    assert!(
        parse_markdown_spanned_with_profile(&source, None)
            .diagnostics
            .is_empty()
    );
    for format in FORMATS {
        let response = call(&format!("fmd.render_{format}"), source_args(&source, None)).unwrap();
        assert!(response.get("warnings").is_none());
        assert_eq!(response.as_object().unwrap().len(), 2);
    }
}

#[test]
fn interactive_source_and_file_exports_keep_warnings_beside_the_owned_manifest() {
    let source = "# Workspace\n\n[broken]:\n\nTail.\n";
    let mut arguments = source_args(source, None);
    arguments.insert("interactiveHtml".into(), Json::Bool(true));
    let response = call("fmd.render_html", arguments).unwrap();
    assert_parser_warnings(&response, source, None, false);
    let expected = franken_markdown::interactive::render_interactive_html_checked(
        &parse_markdown_with_profile(source, None),
        source,
        &HtmlOptions::default(),
    )
    .unwrap();
    assert_eq!(content(&response), expected);

    let root = scratch();
    let input = root.join("workspace.md");
    fs::write(&input, source).unwrap();
    let mut arguments = file_args(&input, "html");
    arguments.insert("interactiveHtml".into(), Json::Bool(true));
    let response = call("fmd.render_file", arguments).unwrap();
    assert_parser_warnings(&response, source, None, false);
    let expected = franken_markdown::interactive::render_interactive_html_checked(
        &parse_markdown_with_profile(source, None),
        source,
        &HtmlOptions {
            title: Some("workspace".into()),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert_eq!(content(&response), expected);
    assert_eq!(fs::read_to_string(input).unwrap(), source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parser_findings_do_not_turn_typed_render_failures_into_success() {
    let mut arguments = source_args("A  \nB  \nC\n\n[broken]:\n", None);
    let options = parse_json(r#"{"optimalPagination":true,"strictPagination":true,"baseFontSize":24,"page":{"margins":{"topPt":360,"bottomPt":360}}}"#).unwrap();
    arguments.extend(options.as_object().unwrap().clone());
    let error = call("fmd.render_pdf", arguments).unwrap_err();
    assert_eq!(error.2, "pagination_infeasible");
}

#[test]
fn stdio_transports_publication_warnings_without_leaking_them_between_requests() {
    let sources = ["# Bad\n\n[broken]:\n", "# Clean\n\nOrdinary text.\n"];
    let mut input = String::new();
    for (index, source) in sources.into_iter().enumerate() {
        let request = Json::Object(BTreeMap::from([
            ("jsonrpc".into(), text("2.0")),
            ("id".into(), Json::Number((index + 1) as f64)),
            ("method".into(), text("tools/call")),
            (
                "params".into(),
                params("fmd.render_html", source_args(source, None)),
            ),
        ]));
        input.push_str(&request.to_json_string());
        input.push('\n');
    }
    let mut output = Vec::new();
    assert_eq!(
        serve_stdio(
            &mut Cursor::new(input),
            &mut output,
            DEFAULT_MAX_INPUT_BYTES,
            MAX_FRAME_BYTES
        )
        .unwrap(),
        2
    );
    let responses: Vec<_> = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|line| parse_json(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 2);
    for (index, source) in sources.into_iter().enumerate() {
        let result = responses[index].get("result").unwrap();
        assert_eq!(
            content(result),
            content(&call("fmd.render_html", source_args(source, None)).unwrap())
        );
        assert_parser_warnings(result, source, None, false);
        assert_eq!(result.get("warnings").is_some(), index == 0);
    }
}
