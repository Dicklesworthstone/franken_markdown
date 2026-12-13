//! Failed emphasis searches must remain bounded after their neighbors are wrapped.
#![allow(clippy::unwrap_used)]

use franken_markdown::html::render_fragment;
use franken_markdown::wasm::{WasmRenderOptions, render_html};
use franken_markdown::{HtmlOptions, TextSelectionRange, parse_markdown, parse_markdown_spanned};

#[test]
fn styled_identifiers_keep_their_literal_underscores_and_later_styles() {
    // Each '_' fails to find an opener. Wrapping the identifier then consumes
    // the text immediately before that '_'. Remembering that text node as a
    // search sentinel made every later '_' scan the entire formatted prefix.
    let source = format!("{}***fin***", "**café_** ".repeat(1024));
    let expected = format!(
        "<p>{}<em><strong>fin</strong></em></p>\n",
        "<strong>café_</strong> ".repeat(1024)
    );
    let parsed = parse_markdown_spanned(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let document = parse_markdown(&source);
    assert_eq!(parsed.to_document(), document);
    assert_eq!(
        render_fragment(&document.blocks, &HtmlOptions::default()),
        expected
    );
    let output = render_html(&source, &WasmRenderOptions::default()).unwrap();
    assert!(output.diagnostics.is_empty());
    assert!(output.html().unwrap().contains(&expected));

    let map = parsed.source_map(&source).unwrap();
    let last = "café_ ".len() * 1023;
    assert_eq!(
        map.rendered_text(),
        format!("{}fin\n\n", "café_ ".repeat(1024))
    );
    for (offset, literal) in [("café".len(), "_"), ("café_ ".len(), "fin")] {
        let start = last + offset;
        let range = TextSelectionRange::new(start, start + literal.len());
        let spans = map.copy_exact_source_ranges(range).unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].span.start, source.rfind(literal).unwrap());
        assert_eq!(spans[0].span.slice(&source), Some(literal));
    }
}

#[test]
fn adjacent_wrappers_without_surviving_text_nodes_keep_search_order() {
    // No original text or delimiter survives between adjacent wrappers.
    // The upper and lower ends of a run may each be consumed several times.
    for (unit, expected) in [
        ("*x_*~~y~~", "<em>x_</em><del>y</del>"),
        ("~~x_~~**y**", "<del>x_</del><strong>y</strong>"),
        ("***x_***~~y~~", "<em><strong>x_</strong></em><del>y</del>"),
    ] {
        let source = unit.repeat(2048);
        let parsed = parse_markdown_spanned(&source);
        assert!(
            parsed.diagnostics.is_empty(),
            "{unit}: {:?}",
            parsed.diagnostics
        );
        let actual = render_fragment(&parsed.into_document().blocks, &HtmlOptions::default());
        assert_eq!(
            actual,
            format!("<p>{}</p>\n", expected.repeat(2048)),
            "{unit}"
        );
    }
}

#[test]
fn a_failed_closer_is_still_available_as_an_opener() {
    for (source, expected) in [
        ("a*b*c", "a<em>b</em>c"),
        ("a**b**c", "a<strong>b</strong>c"),
        ("a~~b~~c", "a<del>b</del>c"),
        ("a***b***c", "a<em><strong>b</strong></em>c"),
        ("*a **b* c**", "<em>a <em><em>b</em> c</em></em>"),
    ] {
        let actual = render_fragment(&parse_markdown(source).blocks, &HtmlOptions::default());
        assert_eq!(actual, format!("<p>{expected}</p>\n"), "{source}");
    }
}

#[test]
fn official_html_attributes_cannot_donate_delimiters_or_trigger_decoding() {
    // CommonMark 0.31.2 examples 21, 31, 344, 475–477. The official output
    // requires trusted raw HTML. The default must still sanitize these tags.
    for (source, expected) in [
        ("<a href=\"/bar\\/)\">\n", "<a href=\"/bar\\/)\">\n"),
        (
            "<a href=\"&ouml;&ouml;.html\">\n",
            "<a href=\"&ouml;&ouml;.html\">\n",
        ),
        ("<a href=\"`\">`\n", "<p><a href=\"`\">`</p>\n"),
        (
            "*<img src=\"foo\" title=\"*\"/>\n",
            "<p>*<img src=\"foo\" title=\"*\"/></p>\n",
        ),
        ("**<a href=\"**\">\n", "<p>**<a href=\"**\"></p>\n"),
        ("__<a href=\"__\">\n", "<p>__<a href=\"__\"></p>\n"),
    ] {
        let doc = parse_markdown(source);
        let trusted = HtmlOptions {
            allow_raw_html: true,
            ..HtmlOptions::default()
        };
        assert_eq!(render_fragment(&doc.blocks, &trusted), expected, "{source}");
        let safe = render_fragment(&doc.blocks, &HtmlOptions::default());
        assert_ne!(safe, expected, "{source}");
        for tag in ["<em>", "<strong>", "<code>"] {
            assert!(!safe.contains(tag), "{source}: {safe}");
        }
    }
    let hostile = "**<a href=\"javascript:alert(1)\" title=\"**\">visible</a>";
    let safe = render_fragment(&parse_markdown(hostile).blocks, &HtmlOptions::default());
    assert!(!safe.contains("javascript:"));
    assert!(safe.contains("visible"));
}
