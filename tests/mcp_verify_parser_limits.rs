//! MCP verification retains parser findings before optional accessibility filtering.
#![cfg(feature = "mcp")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::Cursor;

use franken_markdown::mcp::{
    DEFAULT_MAX_INPUT_BYTES, JsonValue as Json, MAX_FRAME_BYTES, handle_tool_call, parse_json,
    serve_stdio,
};
use franken_markdown::{PdfOptions, Profile, parse_markdown_spanned_with_profile};

fn text(value: impl Into<String>) -> Json {
    Json::String(value.into())
}

fn params(source: &str, profile: Option<Profile>, a11y: bool) -> Json {
    let mut arguments = BTreeMap::from([
        ("markdown".into(), text(source)),
        ("a11y".into(), Json::Bool(a11y)),
    ]);
    if let Some(profile) = profile {
        arguments.insert("profile".into(), text(profile.as_str()));
    }
    Json::Object(BTreeMap::from([
        ("name".into(), text("fmd.verify")),
        ("arguments".into(), Json::Object(arguments)),
    ]))
}

fn call(source: &str, profile: Option<Profile>, a11y: bool) -> Json {
    handle_tool_call(
        Some(&params(source, profile, a11y)),
        DEFAULT_MAX_INPUT_BYTES,
    )
    .unwrap()
}

fn array(value: &Json) -> &[Json] {
    let Json::Array(items) = value else {
        panic!("expected array");
    };
    items
}

fn content(response: &Json) -> &str {
    assert_eq!(response.get("isError"), Some(&Json::Bool(false)));
    let items = array(response.get("content").unwrap());
    assert_eq!(items.len(), 1);
    items[0].get("text").and_then(Json::as_str).unwrap()
}

fn report(response: &Json) -> Json {
    parse_json(content(response)).unwrap()
}

fn codes(report: &Json) -> Vec<&str> {
    array(report.get("findings").unwrap())
        .iter()
        .map(|finding| finding.get("code").and_then(Json::as_str).unwrap())
        .collect()
}

// Hash the serialized wire body independently of the report-construction API.
// Adding a parser finding must move the digest and leave it reproducible.
fn assert_digest(response: &Json) {
    let report = report(response);
    let digest = report.get("digest").and_then(Json::as_str).unwrap();
    let body =
        content(response).replacen(&format!("\"digest\":\"{digest}\""), "\"digest\":\"\"", 1);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in body.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    assert_eq!(digest, format!("fnv1a64:{hash:016x}"));
}

fn work_limited() -> String {
    // An established parser counterexample: rejected containing links
    // reconsider nested candidates until the bounded work budget is exhausted.
    format!("{}leaf{}", "[".repeat(32), "](/target)".repeat(32))
}

#[test]
fn work_fallback_reports_each_original_utf8_crlf_range_and_keeps_layout() {
    let hostile = format!("café {}", work_limited());
    let source = format!(
        "# Café\0\r\n\r\n{hostile}\r\n\r\n[good](/ok)\r\n\r\n{hostile}\r\n\r\nA final paragraph.\r\n"
    );
    let parsed = parse_markdown_spanned_with_profile(&source, None);
    let occurrences: Vec<_> = source.match_indices(&hostile).collect();
    assert_eq!(occurrences.len(), 2);
    assert_eq!(parsed.diagnostics.len(), occurrences.len());
    let baseline =
        franken_markdown::verify::verify_pdf_result(&parsed.to_document(), &PdfOptions::default())
            .unwrap();
    let baseline_json = parse_json(&franken_markdown::verify::to_json(&baseline)).unwrap();
    let response = call(&source, None, false);
    let actual = report(&response);
    let findings = array(actual.get("findings").unwrap());
    for (diagnostic, (start, _)) in parsed.diagnostics.iter().zip(occurrences) {
        assert_eq!(diagnostic.code, "inline_work_limit");
        assert_eq!(diagnostic.span.start, start);
        assert_eq!(diagnostic.span.end, start + hostile.len());
        let detail = format!(
            "{} (source bytes {}..{})",
            diagnostic.message,
            start,
            start + hostile.len(),
        );
        assert_eq!(
            findings
                .iter()
                .filter(|finding| {
                    finding.get("code").and_then(Json::as_str) == Some("inline_work_limit")
                        && finding.get("detail").and_then(Json::as_str) == Some(detail.as_str())
                })
                .count(),
            1
        );
    }
    assert_eq!(
        codes(&actual)
            .iter()
            .filter(|code| **code == "inline_work_limit")
            .count(),
        2
    );
    assert_eq!(actual.get("verdict"), Some(&text("findings")));
    assert_eq!(actual.get("pages"), baseline_json.get("pages"));
    assert_eq!(actual.get("anchors"), baseline_json.get("anchors"));
    assert_ne!(actual.get("digest"), baseline_json.get("digest"));
    assert!(content(&response).contains("A final paragraph."));
    assert_digest(&response);
}

#[test]
fn other_parser_findings_preserve_container_spans_and_source_order() {
    let source = "\u{feff}---\r\ntitle: Café\r\n---\r\n\r\n-\t[broken]:\r\n\r\n>\t~~~rust\r\n>\tlet value = \"λ\";\r\n\r\nOutside.\r\n";
    let parsed = parse_markdown_spanned_with_profile(source, None);
    assert_eq!(parsed.diagnostics.len(), 2);
    assert_eq!(parsed.diagnostics[0].span.slice(source), Some("[broken]:"));
    assert_eq!(
        parsed.diagnostics[1].span.slice(source),
        Some("~~~rust\r\n>\tlet value = \"λ\";\r\n")
    );
    let response = call(source, None, false);
    let actual = report(&response);
    let findings: Vec<_> = array(actual.get("findings").unwrap())
        .iter()
        .filter(|finding| {
            matches!(
                finding.get("code").and_then(Json::as_str),
                Some("malformed_reference" | "unclosed_fence")
            )
        })
        .collect();
    assert_eq!(findings.len(), 2);
    for (finding, diagnostic) in findings.iter().zip(&parsed.diagnostics) {
        assert_eq!(
            finding.get("code").and_then(Json::as_str),
            Some(diagnostic.code)
        );
        assert_eq!(
            finding.get("detail"),
            Some(&text(format!(
                "{} (source bytes {}..{})",
                diagnostic.message, diagnostic.span.start, diagnostic.span.end
            )))
        );
    }
    assert!(content(&response).contains("Outside."));
    assert_digest(&response);
}

#[test]
fn diagnostics_follow_the_selected_authoring_grammar() {
    let source = "# Café\r\n\r\n[top]:\r\n: Definition.\r\n\r\n> [quote]:\r\n> : Definition.\r\n";
    for profile in [None, Some(Profile::GfmPlus), Some(Profile::CommonMarkGfm)] {
        let parsed = parse_markdown_spanned_with_profile(source, profile);
        let response = call(source, profile, false);
        let actual = report(&response);
        let malformed = codes(&actual)
            .into_iter()
            .filter(|code| *code == "malformed_reference")
            .count();
        if profile == Some(Profile::CommonMarkGfm) {
            assert_eq!(malformed, 2);
            assert_eq!(
                parsed
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.span.slice(source).unwrap())
                    .collect::<Vec<_>>(),
                ["[top]:", "[quote]:"]
            );
        } else {
            assert!(parsed.diagnostics.is_empty());
            assert_eq!(malformed, 0);
            let expected = franken_markdown::verify::verify_pdf_result(
                &parsed.into_document(),
                &PdfOptions {
                    profile,
                    ..PdfOptions::default()
                },
            )
            .unwrap();
            assert_eq!(
                content(&response),
                franken_markdown::verify::to_json(&expected)
            );
        }
        assert_digest(&response);
    }
}

#[test]
fn ordinary_and_literal_code_controls_keep_the_existing_report_and_digest() {
    let hostile = work_limited();
    for source in [
        "# A document\n\nAn ordinary paragraph with **emphasis**.\n".to_owned(),
        format!("~~~text\n{hostile}\n~~~\n\nTail.\n"),
        format!("\u{60}{hostile}\u{60}\n\nTail.\n"),
    ] {
        let parsed = parse_markdown_spanned_with_profile(&source, None);
        assert!(parsed.diagnostics.is_empty());
        let expected = franken_markdown::verify::verify_pdf_result(
            &parsed.into_document(),
            &PdfOptions::default(),
        )
        .unwrap();
        let response = call(&source, None, false);
        assert_eq!(
            content(&response),
            franken_markdown::verify::to_json(&expected)
        );
        assert_digest(&response);
    }
}

#[test]
fn accessibility_filter_keeps_its_scope_and_refreshes_the_digest() {
    let source = format!("# One\n\n### Three\n\n{}\n", work_limited());
    let full = call(&source, None, false);
    let filtered = call(&source, None, true);
    let full_report = report(&full);
    let filtered_report = report(&filtered);
    assert!(codes(&full_report).contains(&"inline_work_limit"));
    assert!(codes(&full_report).contains(&"heading_level_skip"));
    assert_eq!(codes(&filtered_report), ["heading_level_skip"]);
    assert_eq!(filtered_report.get("pages"), full_report.get("pages"));
    assert_ne!(filtered_report.get("digest"), full_report.get("digest"));
    assert_digest(&full);
    assert_digest(&filtered);
}

#[test]
fn stdio_preserves_parser_findings_without_leaking_them_to_the_next_request() {
    let hostile = format!("# Café\r\n\r\n{}\r\n", work_limited());
    let clean = "# Clean\n\nOrdinary text.\n";
    let mut input = String::new();
    for (id, source) in [(1, hostile.as_str()), (2, clean)] {
        let request = Json::Object(BTreeMap::from([
            ("jsonrpc".into(), text("2.0")),
            ("id".into(), Json::Number(f64::from(id))),
            ("method".into(), text("tools/call")),
            ("params".into(), params(source, None, false)),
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
            MAX_FRAME_BYTES,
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
    for (index, source) in [hostile.as_str(), clean].into_iter().enumerate() {
        assert_eq!(
            responses[index].get("id").and_then(Json::as_u64),
            Some(index as u64 + 1)
        );
        let result = responses[index].get("result").unwrap();
        assert_eq!(content(result), content(&call(source, None, false)));
        assert_eq!(
            codes(&report(result)).contains(&"inline_work_limit"),
            index == 0
        );
        assert_digest(result);
    }
}
