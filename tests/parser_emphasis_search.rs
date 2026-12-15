//! Failed emphasis searches must remain bounded after their neighbors are wrapped.
#![allow(clippy::unwrap_used)]

use franken_markdown::ast::{Block, Inline};
use franken_markdown::html::render_fragment;
use franken_markdown::wasm::{WasmRenderOptions, render_html};
use franken_markdown::{
    HtmlOptions, TextSelectionRange, parse_markdown, parse_markdown_profiled,
    parse_markdown_spanned, render_html_document,
};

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

#[test]
fn official_inline_html_examples_preserve_ast_spans_unicode_flanking_and_wasm_parity() {
    // CommonMark 0.31.2 examples 21, 31, 344, 475, 476, 477: distinguish exact
    // AST parsing (and trusted raw-HTML serialization) from default sanitization.
    let cases: [(&str, Vec<Block>, &str); 6] = [
        (
            "<a href=\"/bar\\/)\">\n",
            vec![Block::HtmlBlock("<a href=\"/bar\\/)\">".into())],
            "<a href=\"/bar\\/)\">\n",
        ),
        (
            "<a href=\"&ouml;&ouml;.html\">\n",
            vec![Block::HtmlBlock("<a href=\"&ouml;&ouml;.html\">".into())],
            "<a href=\"&ouml;&ouml;.html\">\n",
        ),
        (
            "<a href=\"`\">`\n",
            vec![Block::Paragraph(vec![
                Inline::Html("<a href=\"`\">".into()),
                Inline::Text("`".into()),
            ])],
            "<p><a href=\"`\">`</p>\n",
        ),
        (
            "*<img src=\"foo\" title=\"*\"/>\n",
            vec![Block::Paragraph(vec![
                Inline::Text("*".into()),
                Inline::Html("<img src=\"foo\" title=\"*\"/>".into()),
            ])],
            "<p>*<img src=\"foo\" title=\"*\"/></p>\n",
        ),
        (
            "**<a href=\"**\">\n",
            vec![Block::Paragraph(vec![
                Inline::Text("**".into()),
                Inline::Html("<a href=\"**\">".into()),
            ])],
            "<p>**<a href=\"**\"></p>\n",
        ),
        (
            "__<a href=\"__\">\n",
            vec![Block::Paragraph(vec![
                Inline::Text("__".into()),
                Inline::Html("<a href=\"__\">".into()),
            ])],
            "<p>__<a href=\"__\"></p>\n",
        ),
    ];

    let trusted_opts = HtmlOptions {
        allow_raw_html: true,
        ..HtmlOptions::default()
    };
    let trusted_wasm = WasmRenderOptions {
        allow_raw_html: true,
        ..WasmRenderOptions::default()
    };
    for (source, expected_blocks, expected_html) in cases {
        let doc = parse_markdown(source);
        assert_eq!(doc.blocks, expected_blocks, "{source:?}");
        assert_eq!(parse_markdown_profiled(source).document, doc, "{source:?}");
        let spanned = parse_markdown_spanned(source);
        assert!(spanned.diagnostics.is_empty(), "{source:?}");
        assert_eq!(spanned.to_document(), doc, "{source:?}");
        for block in &spanned.blocks {
            assert!(block.span.start <= block.span.end && block.span.end <= source.len());
        }
        assert_eq!(
            render_fragment(&doc.blocks, &trusted_opts),
            expected_html,
            "{source:?}"
        );
        // Native and WASM HTML must agree byte-for-byte in both default and trusted modes.
        let native_safe = render_html_document(&doc, &HtmlOptions::default()).unwrap();
        let wasm_safe = render_html(source, &WasmRenderOptions::default()).unwrap();
        assert_eq!(wasm_safe.bytes, native_safe.as_bytes(), "{source:?}");
        let native_trusted = render_html_document(&doc, &trusted_opts).unwrap();
        let wasm_trusted = render_html(source, &trusted_wasm).unwrap();
        assert_eq!(wasm_trusted.bytes, native_trusted.as_bytes(), "{source:?}");
    }

    // Neighboring Unicode punctuation, flanking delimiters, entities, escapes, and code spans.
    for (source, expected) in [
        (
            "café *<img src=\"foo\" title=\"*\"/>* naïve\n",
            "<p>café <em><img src=\"foo\" title=\"*\"/></em> naïve</p>\n",
        ),
        (
            "«*<img src=\"foo\" title=\"*\"/>*»\n",
            "<p>«<em><img src=\"foo\" title=\"*\"/></em>»</p>\n",
        ),
        (
            "**<a href=\"**\">café</a>**\n",
            "<p><strong><a href=\"**\">café</a></strong></p>\n",
        ),
        (
            "__<a href=\"__\">café</a>__\n",
            "<p><strong><a href=\"__\">café</a></strong></p>\n",
        ),
        (
            "<a href=\"`\">`code`</a>\n",
            "<p><a href=\"`\"><code>code</code></a></p>\n",
        ),
        (
            "<a href=\"/bar\\/)\">\n\n\\*escaped\\*\n",
            "<a href=\"/bar\\/)\">\n<p>*escaped*</p>\n",
        ),
        (
            "<a href=\"&ouml;&ouml;.html\">\n\n&ouml;\n",
            "<a href=\"&ouml;&ouml;.html\">\n<p>ö</p>\n",
        ),
    ] {
        let doc = parse_markdown(source);
        assert_eq!(
            render_fragment(&doc.blocks, &trusted_opts),
            expected,
            "{source:?}"
        );
    }

    // Deep/unbalanced raw-HTML attribute delimiters stay bounded without spurious emphasis.
    let repeated = "**<a href=\"**\"> ".repeat(1024);
    let parsed = parse_markdown_spanned(&repeated);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let safe = render_fragment(&parsed.to_document().blocks, &HtmlOptions::default());
    assert!(!safe.contains("<strong>"));
}
