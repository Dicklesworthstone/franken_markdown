//! Source-aware typography through the real MCP book publication and verifier.
#![cfg(feature = "mcp")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::book::{
    BookInput, BookParseOptions, BookRenderer, BookSourceLocation, LinkSourcePrecision,
    render_book_site,
};
use franken_markdown::mcp::{
    DEFAULT_MAX_INPUT_BYTES, JsonValue as Json, base64_encode, handle_tool_call, parse_json,
    tools_list_result,
};
use franken_markdown::{HtmlOptions, PdfASettings, PdfOptions};

type Failure = (i32, String, &'static str);

const START: &str = "# \"Start--here\"...\n\n{{#include ../parts/body.md}}\n\n[first](../target.md#a-b) [second](../target.md#ab).\n";
const TARGET: &str = "# A--B\n\n# AB\n\n[local](#a-b).\n";
const INCLUDED: &str = "He said \"it's done\"---twice... a\\-\\-b &quot;literal&quot; &#39;plain&#39;.\n\n`\"--code\"` [included](../target.md#a-b) [external](https://example.invalid/a--b?...).\n";

fn object<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}
fn text(value: &str) -> Json {
    Json::String(value.to_string())
}
fn array(value: &Json) -> &[Json] {
    match value {
        Json::Array(items) => items,
        _ => panic!("expected an array"),
    }
}
fn set(args: &mut Json, name: &str, value: Json) {
    match args {
        Json::Object(fields) => {
            fields.insert(name.to_string(), value);
        }
        _ => panic!("expected an object"),
    }
}
fn input(path: &str, source: &str) -> BookInput {
    BookInput {
        path: path.to_string(),
        source: source.to_string(),
    }
}
fn source(input: &BookInput) -> Json {
    object([
        ("path", text(&input.path)),
        ("markdown", text(&input.source)),
    ])
}
fn sources() -> (Vec<BookInput>, Vec<BookInput>) {
    (
        vec![input("guide/start.md", START), input("target.md", TARGET)],
        vec![input("parts/body.md", INCLUDED)],
    )
}
fn source_args(chapters: &[BookInput], includes: &[BookInput]) -> Json {
    object([
        (
            "chapters",
            Json::Array(chapters.iter().map(source).collect()),
        ),
        (
            "includeSources",
            Json::Array(includes.iter().map(source).collect()),
        ),
    ])
}
fn args() -> Json {
    let (chapters, includes) = sources();
    source_args(&chapters, &includes)
}
fn smart_options() -> BookParseOptions {
    BookParseOptions {
        profile: None,
        smart_punctuation: true,
    }
}
fn core() -> BookRenderer {
    let (chapters, includes) = sources();
    BookRenderer::from_sources_with_options(&chapters, &includes, smart_options()).unwrap()
}
fn call(name: &str, args: Json) -> Result<Json, Failure> {
    handle_tool_call(
        Some(&object([("name", text(name)), ("arguments", args)])),
        DEFAULT_MAX_INPUT_BYTES,
    )
}
fn content(result: &Json, index: usize) -> &str {
    array(result.get("content").unwrap())[index]
        .get("text")
        .and_then(Json::as_str)
        .unwrap()
}
fn receipt(args: Json) -> Json {
    let result = call("fmd.render_book", args).unwrap();
    assert_eq!(result.get("isError"), Some(&Json::Bool(false)));
    parse_json(content(&result, 0)).unwrap()
}

#[test]
fn all_book_formats_consume_the_same_source_aware_policy() {
    let renderer = core();
    let html = renderer.render_chapter_html(0).unwrap();
    assert_eq!(renderer.book().chapters[0].title, "“Start–here”…");
    assert!(html.contains("“it’s done”—twice… a--b \"literal\" 'plain'"));
    assert!(html.contains("<code>\"--code\"</code>"));
    assert!(html.contains("https://example.invalid/a--b?..."));
    assert!(html.contains("target.html#ab\">first"));
    assert!(html.contains("target.html#ab-2\">second"));
    assert_eq!(renderer.validate_links().unwrap().finding_count(), 0);

    let mut request = args();
    set(&mut request, "smartPunctuation", Json::Bool(true));
    set(&mut request, "strictLinks", Json::Bool(true));
    set(&mut request, "to", text("all"));
    let publication = receipt(request);
    assert_eq!(
        publication.get("sourceBytes").and_then(Json::as_u64),
        Some(renderer.source_length() as u64)
    );
    let expected = [
        (
            "pdf",
            renderer
                .render_pdf_with_options(&PdfOptions::default(), PdfASettings::OFF)
                .unwrap(),
        ),
        (
            "epub",
            franken_markdown::epub::render_book_epub(renderer.book(), &HtmlOptions::default())
                .unwrap(),
        ),
        (
            "site",
            render_book_site(renderer.book(), &HtmlOptions::default()).unwrap(),
        ),
    ];
    let outputs = array(publication.get("outputs").unwrap());
    assert_eq!(outputs.len(), expected.len());
    for (output, (format, bytes)) in outputs.iter().zip(expected) {
        assert_eq!(output.get("format").and_then(Json::as_str), Some(format));
        assert_eq!(
            output.get("data").and_then(Json::as_str),
            Some(base64_encode(&bytes).as_str())
        );
        // A source policy must also be consumed when no PDF is requested.
        if format != "pdf" {
            let mut request = args();
            set(&mut request, "smartPunctuation", Json::Bool(true));
            set(&mut request, "to", text(format));
            let individual = receipt(request);
            assert_eq!(array(individual.get("outputs").unwrap()), [output.clone()]);
        }
    }
}

#[test]
fn navigation_and_pdf_verification_use_transformed_heading_identity() {
    let renderer = core();
    let mut request = args();
    set(&mut request, "smartPunctuation", Json::Bool(true));
    let navigation = call("fmd.verify_book", request.clone()).unwrap();
    assert_eq!(
        content(&navigation, 0),
        renderer.validate_links_with_sources().unwrap().to_json()
    );
    set(&mut request, "target", text("navigation"));
    assert_eq!(
        navigation,
        call("fmd.verify_book", request.clone()).unwrap()
    );

    set(&mut request, "target", text("pdf"));
    let expected = renderer
        .verify_pdf_with_options(&PdfOptions::default(), PdfASettings::OFF)
        .unwrap();
    assert!(
        expected
            .layout
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .any(|run| run.text == "A–B")
    );
    for (source, resolved) in [
        ("../target.md#a-b", "/target.md#ab"),
        ("../target.md#ab", "/target.md#ab-2"),
    ] {
        assert!(expected.destinations.iter().any(|destination| {
            destination.parsed_destination.as_deref() == Some(source)
                && destination.destination == resolved
                && destination.status == "resolved"
        }));
    }
    let actual = call("fmd.verify_book", request).unwrap();
    assert_eq!(content(&actual, 0), expected.to_json().unwrap());
}

#[test]
fn literal_defaults_and_false_keep_existing_publication_and_verification_bytes() {
    for tool in ["fmd.render_book", "fmd.verify_book"] {
        let mut request = args();
        if tool == "fmd.render_book" {
            set(&mut request, "to", text("all"));
        }
        let omitted = call(tool, request.clone()).unwrap();
        set(&mut request, "smartPunctuation", Json::Bool(false));
        assert_eq!(omitted, call(tool, request.clone()).unwrap());
        if tool == "fmd.render_book" {
            set(&mut request, "smartPunctuation", Json::Bool(true));
            assert_ne!(omitted, call(tool, request).unwrap());
        }
    }
    let mut request = args();
    set(&mut request, "target", text("pdf"));
    let omitted = call("fmd.verify_book", request.clone()).unwrap();
    set(&mut request, "smartPunctuation", Json::Bool(false));
    assert_eq!(omitted, call("fmd.verify_book", request).unwrap());
}

#[test]
fn parser_diagnostics_and_original_include_ranges_survive_typography() {
    let chapters = [
        input(
            "start.md",
            "# Start--here\n\n{{#include parts/shared.md}}\n",
        ),
        input("target.md", "# Target"),
    ];
    let included = "\u{feff}“Unicode”\r\n\r\nHe said \"yes\"... &quot;literal&quot;.\r\n\r\n[missing](../target.md#missing)\r\n\r\n[broken]:\r\n";
    let includes = [input("parts/shared.md", included)];
    let renderer =
        BookRenderer::from_sources_with_options(&chapters, &includes, smart_options()).unwrap();
    let links = renderer.validate_links_with_sources().unwrap();
    let location = links.source_location(0, 0).unwrap();
    assert_eq!(location.precision, LinkSourcePrecision::Destination);
    let BookSourceLocation::Mapped(ranges) = &location.source else {
        panic!("missing include location")
    };
    assert_eq!(ranges[0].path, "parts/shared.md");
    assert_eq!(
        &included[ranges[0].start..ranges[0].end],
        "../target.md#missing"
    );
    assert!(!renderer.source_diagnostics().is_empty());

    let mut request = source_args(&chapters, &includes);
    let literal = call("fmd.verify_book", request.clone()).unwrap();
    set(&mut request, "smartPunctuation", Json::Bool(true));
    let smart = call("fmd.verify_book", request.clone()).unwrap();
    assert_eq!(smart, literal);
    assert_eq!(content(&smart, 0), links.to_json());
    assert_eq!(content(&smart, 1), renderer.source_diagnostics().to_json());
    set(&mut request, "to", text("site"));
    let publication = receipt(request.clone());
    assert_eq!(
        publication.get("sourceDiagnostics"),
        Some(&parse_json(content(&smart, 1)).unwrap())
    );
    set(&mut request, "strictLinks", Json::Bool(true));
    assert_eq!(
        call("fmd.render_book", request).unwrap_err().2,
        "book_links_failed"
    );
}

#[test]
fn smart_policy_keeps_profile_specific_include_protection() {
    let chapters = [input(
        "one.md",
        "# Heading--here\n\n`Term\n: definition\n{{#include absent.md}}\ntail`\n",
    )];
    for tool in ["fmd.render_book", "fmd.verify_book"] {
        let mut request = source_args(&chapters, &[]);
        set(&mut request, "smartPunctuation", Json::Bool(true));
        set(&mut request, "profile", text("commonmark-gfm"));
        if tool == "fmd.render_book" {
            set(&mut request, "to", text("site"));
        }
        assert_eq!(
            call(tool, request.clone()).unwrap().get("isError"),
            Some(&Json::Bool(false))
        );
        set(&mut request, "profile", text("gfm-plus"));
        assert_eq!(call(tool, request).unwrap_err().2, "invalid_book_sources");
    }
}

#[test]
fn non_boolean_policy_is_rejected_before_source_or_resource_processing() {
    for value in [
        Json::Null,
        text("true"),
        Json::Number(1.0),
        Json::Array(vec![]),
        object([]),
    ] {
        for (tool, target) in [
            ("fmd.render_book", None),
            ("fmd.verify_book", None),
            ("fmd.verify_book", Some("pdf")),
        ] {
            let mut request = object([("smartPunctuation", value.clone())]);
            if let Some(target) = target {
                set(&mut request, "target", text(target));
            }
            let failure = call(tool, request).unwrap_err();
            assert_eq!(failure.2, "invalid_params");
            assert!(failure.1.contains("smartPunctuation"));
            assert!(failure.1.contains("boolean"));
        }
    }
    let mut request = args();
    set(&mut request, "smartPunctuation", Json::Bool(true));
    set(&mut request, "pageNumbers", Json::Bool(false));
    assert_eq!(
        call("fmd.verify_book", request).unwrap_err().2,
        "invalid_params"
    );
}

#[test]
fn discovery_advertises_the_policy_for_every_book_source_request() {
    let list = tools_list_result();
    for name in ["fmd.render_book", "fmd.verify_book"] {
        let tool = array(list.get("tools").unwrap())
            .iter()
            .find(|tool| tool.get("name").and_then(Json::as_str) == Some(name))
            .unwrap();
        let schema = tool.get("inputSchema").unwrap();
        let fields = schema.get("properties").unwrap();
        assert_eq!(
            fields
                .get("smartPunctuation")
                .unwrap()
                .get("type")
                .and_then(Json::as_str),
            Some("boolean")
        );
        assert!(!array(schema.get("required").unwrap()).contains(&text("smartPunctuation")));
        if name == "fmd.verify_book" {
            let source_only = array(schema.get("allOf").unwrap())[0]
                .get("else")
                .unwrap()
                .get("properties")
                .unwrap();
            assert_eq!(source_only.get("smartPunctuation"), None);
            assert_eq!(source_only.get("pageNumbers"), Some(&Json::Bool(false)));
        }
    }
}
