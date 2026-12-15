//! Smart punctuation must not disconnect or retarget source-owned navigation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::book::validation::{
    DocumentLinkAnalysis, ReferenceKind, analyze_document_links,
};
use franken_markdown::{
    Block, Document, HtmlOptions, Inline, PdfOptions, parse_markdown, render_html_document,
    render_pdf_document, smarten_punctuation,
};

fn transform(source: &str) -> (Document, DocumentLinkAnalysis) {
    let mut document = parse_markdown(source);
    let original = analyze_document_links(&document).unwrap();
    smarten_punctuation(&mut document);
    let once = document.clone();
    smarten_punctuation(&mut document);
    assert_eq!(document, once, "navigation remapping must be idempotent");
    (document, original)
}

fn assert_targets_preserved(original: &DocumentLinkAnalysis, document: &Document) {
    let current = analyze_document_links(document).unwrap();
    assert_eq!(current.references.len(), original.references.len());
    for (old, new) in original.references.iter().zip(&current.references) {
        if old.finding.is_none() && old.target_block_index.is_some() {
            assert_eq!(new.finding, None, "lost {}", old.destination);
            assert_eq!(
                new.target_block_index, old.target_block_index,
                "retargeted {} to {}",
                old.destination, new.destination
            );
        }
    }
}

fn links(document: &Document) -> Vec<String> {
    fn inlines(nodes: &[Inline], out: &mut Vec<String>) {
        for inline in nodes {
            match inline {
                Inline::Link { dest, content, .. } => {
                    out.push(dest.clone());
                    inlines(content, out);
                }
                Inline::Emphasis(inner) | Inline::Strong(inner) | Inline::Strikethrough(inner) => {
                    inlines(inner, out);
                }
                _ => {}
            }
        }
    }
    fn blocks(nodes: &[Block], out: &mut Vec<String>) {
        for block in nodes {
            match block {
                Block::Heading {
                    inlines: content, ..
                }
                | Block::Paragraph(content) => {
                    inlines(content, out);
                }
                Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                    blocks(inner, out);
                }
                Block::List(list) => {
                    for item in &list.items {
                        blocks(&item.blocks, out);
                    }
                }
                Block::Table(table) => {
                    for content in table.head.iter().chain(table.rows.iter().flatten()) {
                        inlines(content, out);
                    }
                }
                Block::DefinitionList(items) => {
                    for item in items {
                        for content in item.terms.iter().chain(&item.definitions) {
                            inlines(content, out);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut result = Vec::new();
    blocks(&document.blocks, &mut result);
    result
}

fn html(document: &Document) -> String {
    render_html_document(
        document,
        &HtmlOptions {
            custom_css: Some(String::new()),
            ..HtmlOptions::default()
        },
    )
    .unwrap()
}

#[test]
fn heading_links_survive_actual_html_pdf_and_svg_publication() {
    let (document, original) = transform("# Pages 1--3\n\n[Jump](#pages-1-3)\n");
    assert_targets_preserved(&original, &document);
    assert_eq!(links(&document), ["#pages-13"]);
    let rendered = html(&document);
    assert!(rendered.contains("id=\"pages-13\""));
    assert!(rendered.contains("href=\"#pages-13\">Jump</a>"));
    assert!(rendered.contains("Pages 1–3"));

    let audit = franken_markdown::pdf::audit_anchors(&document);
    assert_eq!(audit.resolved, 1);
    assert!(audit.unresolved.is_empty());
    let pdf = render_pdf_document(&document, &PdfOptions::default()).unwrap();
    let pdf = String::from_utf8_lossy(&pdf);
    let annotations: Vec<_> = pdf
        .split("endobj")
        .filter(|object| object.contains("/Subtype /Link"))
        .collect();
    assert_eq!(annotations.len(), 1);
    assert!(annotations[0].contains("/Dest ["));

    let (svg, _, warnings) = franken_markdown::svg::render_svg_with_diagnostics(
        &document,
        &franken_markdown::svg::SvgOptions::default(),
    );
    assert!(
        warnings
            .iter()
            .all(|warning| warning.code != "svg_link_unresolved")
    );
    let svg = String::from_utf8(svg).unwrap();
    assert!(svg.contains("<view "));
    assert!(svg.contains("<a "));
}

#[test]
fn colliding_titles_duplicates_and_literal_suffixes_keep_source_ownership() {
    let source = "# Range 1--3\n\n# Range 13\n\n# Range 1--3\n\n# Range 13-2\n\n\
        [first](#range-1-3) [second](#range-13) [duplicate](#range-1-3-2) \
        [literal](#range-13-2) [alias](#range-1--3-1)";
    let (document, original) = transform(source);
    assert_targets_preserved(&original, &document);
    assert_eq!(
        links(&document),
        [
            "#range-13",
            "#range-13-2",
            "#range-13-3",
            "#range-13-2-2",
            "#range-13-3"
        ]
    );
    let rendered = html(&document);
    for target in ["range-13", "range-13-2", "range-13-3", "range-13-2-2"] {
        assert!(rendered.contains(&format!("id=\"{target}\"")));
    }
}

#[test]
fn note_and_citation_targets_follow_their_source_when_heading_reservations_change() {
    let source = "# fn--note\n\n# fnref--1\n\nClaim[^note], companion[^note-2].\n\n\
        [heading](#fn-note) [note](#fn-note-3) [other](#fn-note-2) \
        [citation](#fnref-1-2) [citation-heading](#fnref-1)\n\n\
        [^note]: Evidence.\n\n[^note-2]: Other evidence.\n";
    let (document, original) = transform(source);
    assert_targets_preserved(&original, &document);
    assert_eq!(
        links(&document),
        ["#fnnote", "#fn-note", "#fn-note-2", "#fnref-1", "#fnref1"]
    );
    let rendered = html(&document);
    assert!(rendered.contains("<li id=\"fn-note\">"));
    assert!(rendered.contains("href=\"#fn-note\">note</a>"));
    assert!(rendered.contains("href=\"#fnref-1\">citation</a>"));
    let current = analyze_document_links(&document).unwrap();
    assert!(
        current
            .references
            .iter()
            .all(|reference| reference.finding.is_none())
    );
}

#[test]
fn omitted_and_nested_note_headings_do_not_shift_source_identity() {
    let source = "[^unused]: # Range 1--3\n\n# Range 1--3\n\n> ## Range 1--3\n\n\
        - ### Range 13\n\nCited[^first].\n\n\
        [note-heading](#range-1-3-3) [list](#range-13) [nested-note](#range-13-2)\n\n\
        [^first]: # Range 1--3\n\n    Nested[^second]. [body](#range-1-3)\n\n\
        [^second]: # Range 13\n";
    let (document, original) = transform(source);
    assert_targets_preserved(&original, &document);
    assert_eq!(
        links(&document),
        ["#range-13-4", "#range-13-3", "#range-13-5", "#range-13"]
    );
    let current = analyze_document_links(&document).unwrap();
    assert!(
        current
            .references
            .iter()
            .all(|reference| reference.finding.is_none())
    );
}

#[test]
fn local_queries_and_encoded_fragments_rebind_once_without_rewriting_other_urls() {
    let source = "# Café--Guide\n\n# Stable\n\n\
        [encoded](?view=print&mode=1#caf%C3%A9%2Dguide) \
        [unicode](#café-guide) [alias](#caf%C3%A9--guide) \
        [stable](?q=1#st%61ble) [double](#caf%25C3%25A9-guide) \
        [bad](#caf%ff-guide) [unknown](#missing) \
        [external](https://example.test/#café-guide) [file](other.md#café-guide) \
        ![unchanged](#café-guide)";
    let (document, original) = transform(source);
    assert_targets_preserved(&original, &document);
    assert_eq!(
        links(&document),
        [
            "?view=print&mode=1#caf%C3%A9guide",
            "#caf%C3%A9guide",
            "#caf%C3%A9guide",
            "?q=1#st%61ble",
            "#caf%25C3%25A9-guide",
            "#caf%ff-guide",
            "#missing",
            "https://example.test/#café-guide",
            "other.md#café-guide",
        ]
    );
    let Block::Paragraph(content) = &document.blocks[2] else {
        panic!("expected the original paragraph");
    };
    assert!(
        content.iter().any(|inline| {
            matches!(inline, Inline::Image { dest, .. } if dest == "#café-guide")
        })
    );
}

#[test]
fn safe_html_rewrites_only_the_actual_local_href_attribute() {
    let raw = "<div>\n\
        <a class='keep' href='?view=print&amp;mode=1#pages%2D1%2D3' title='--'>Raw</a>\n\
        <img src='#pages-1-3' alt='...'>\n\
        <!-- <a href='#pages-1-3'>Comment</a> -->\n\
        <a href='https://example.test/#pages-1-3'>External</a>\n\
        <a href='#missing' data-ref='#pages-1-3'>Unknown</a>\n\
        </div>\n";
    let source = format!("# Pages 1--3\n\n{raw}");
    let (document, original) = transform(&source);
    assert_targets_preserved(&original, &document);
    let Block::HtmlBlock(rewritten) = &document.blocks[1] else {
        panic!("expected the original HTML block");
    };
    assert_eq!(
        rewritten.trim_end(),
        raw.replace(
            "href='?view=print&amp;mode=1#pages%2D1%2D3'",
            "href=\"?view=print&amp;mode=1#pages-13\""
        )
        .trim_end()
    );
}

#[test]
fn punctuation_that_keeps_ids_preserves_original_fragment_and_html_spellings() {
    let source = "# \"Quoted\"...\n\n[encoded](?view=print#%71uoted)\n\n\
        <a href='#quoted' title='\"--\"'>Raw</a>\n";
    let (document, original) = transform(source);
    assert_targets_preserved(&original, &document);
    assert_eq!(links(&document), ["?view=print#%71uoted"]);
    let current = analyze_document_links(&document).unwrap();
    assert!(
        current
            .references
            .iter()
            .filter(|reference| reference.kind == ReferenceKind::Link)
            .all(|reference| reference.finding.is_none())
    );
    let Block::Paragraph(content) = &document.blocks[2] else {
        panic!("expected inline HTML paragraph");
    };
    assert!(content.iter().any(|inline| {
        matches!(inline, Inline::Html(raw) if raw == "<a href='#quoted' title='\"--\"'>")
    }));
}

#[test]
fn source_punctuation_preserves_escapes_and_character_references() {
    for (source, expected) in [
        (r#"a\-\-b -- c"#, "a--b – c"),
        (r#"\.\.\. and ..."#, "... and …"),
        (r#"\"hi\" and "hi""#, "\"hi\" and “hi”"),
        ("&quot;hi&#34; and 'hi'", "\"hi\" and ‘hi’"),
        ("x&#45;-y; a--b", "x--y; a–b"),
        ("a\u{0}b &#0; &quot;...", "a�b � \"…"),
    ] {
        let parsed = franken_markdown::parse::parse_with_smart_punctuation(source, None);
        assert_eq!(
            parsed,
            franken_markdown::parse_markdown(expected),
            "{source}"
        );
    }
}

#[test]
fn protected_marks_survive_link_emphasis_and_image_description_parsing() {
    let source = r#"[\"*hi*\" -- ok](/a--b "a--b") and ![\"--\"](/x)"#;
    let expected = r#"["*hi*" – ok](/a--b "a--b") and !["--"](/x)"#;
    assert_eq!(
        franken_markdown::parse::parse_with_smart_punctuation(source, None),
        franken_markdown::parse_markdown(expected)
    );
}

#[test]
fn escaped_and_smartened_headings_keep_distinct_source_targets() {
    let source = "# Range 1\\-\\-3\n\n# Range 1--3\n\n[exact](#range-1-3) [smart](#range-1-3-2)";
    let original = analyze_document_links(&parse_markdown(source)).unwrap();
    let document = franken_markdown::parse::parse_with_smart_punctuation(source, None);
    assert_targets_preserved(&original, &document);
    assert_eq!(links(&document), ["#range-1-3", "#range-13"]);
    assert!(html(&document).contains(">Range 1--3</h1>"));
}

#[test]
fn mixed_escaped_dashes_ellipses_quotes_and_references_stay_literal() {
    for (source, expected) in [
        // Partial escapes inside dash and ellipsis runs keep the entire run literal.
        (
            r#"\--- and --\- and -\-- and \-\-\- and ---"#,
            "--- and --- and --- and --- and —",
        ),
        (r#"a\--b, a-\-b, a\-\-b, a--b"#, "a--b, a--b, a--b, a–b"),
        (
            r#"a\----b and a---\-b and a----b"#,
            "a----b and a----b and a----b",
        ),
        (
            r#"\... and .\.. and ..\. and \.\.\. and ..."#,
            "... and ... and ... and ... and …",
        ),
        (
            r#"a\....b and a...\.b and a....b"#,
            "a....b and a....b and a....b",
        ),
        (
            "&#45;-- and --&#45; and &#45;&#45; and &#x2d;&#x2d; and --",
            "--- and --- and -- and -- and –",
        ),
        (
            "&#46;.. and ..&#46; and &#46;&#46;&#46; and ...",
            "... and ... and ... and …",
        ),
        // Escaped and referenced quotes stay straight while unescaped neighbours still curl.
        (
            r#"\"hi\" and \'hi\' and "hi" and 'hi'"#,
            "\"hi\" and 'hi' and “hi” and ‘hi’",
        ),
        (
            r#"\"hello" and "hello\" and \'hello' and 'hello\'"#,
            "\"hello” and “hello\" and 'hello’ and ‘hello'",
        ),
        (
            r#"\"'nested'\" and '\"nested\"'"#,
            "\"‘nested’\" and ‘\"nested\"’",
        ),
        (
            r#""it\'s" and \"it's\" and \'tis and \'90s"#,
            "“it's” and \"it’s\" and 'tis and '90s",
        ),
        (r#"\\"hi\\" and \\\"hi\\\""#, r#"\\“hi\\” and \\"hi\\""#),
        (
            "&quot;hi&quot; and &#34;hi&#34; and &#x22;hi&#x22;",
            "\"hi\" and \"hi\" and \"hi\"",
        ),
        (
            "&apos;hi&apos; and &#39;hi&#39; and &#x27;hi&#x27;",
            "'hi' and 'hi' and 'hi'",
        ),
    ] {
        let parsed = franken_markdown::parse::parse_with_smart_punctuation(source, None);
        assert!(
            !format!("{parsed:?}").contains("\\0"),
            "private marker leaked into AST for {source}: {parsed:?}"
        );
        assert_eq!(
            parsed,
            parse_markdown(expected),
            "mismatch for source: {source}"
        );
    }
}

#[test]
fn escaped_punctuation_agrees_across_html_pdf_epub_and_svg_containers() {
    let source = "\
# \"Smart\" \\--- \\\"Literal\\\"

> A\\--B and \"quoted\" and &quot;ref&quot; and &#39;single&#39; and \\.\\.\\. vs ...

- *\\'kept\\'* and 'curled'
- ![\"alt\" \\-\\-](pic.png)

| Col |
| --- |
| \\--- and --- |

Term \"t\"
: \\\"def\\\" and a--b

Note[^n].

[^n]: \\\"note\\\" and 'ok'
";
    let document = franken_markdown::parse::parse_with_smart_punctuation(source, None);
    let debug = format!("{document:?}");
    assert!(!debug.contains("\\0"), "NUL sentinel leaked: {debug}");

    let expected = "\
# “Smart” --- \"Literal\"

> A--B and “quoted” and \"ref\" and 'single' and ... vs …

- *'kept'* and ‘curled’
- ![\"alt\" --](pic.png)

| Col |
| --- |
| --- and — |

Term “t”
: \"def\" and a–b

Note[^n].

[^n]: \"note\" and ‘ok’
";
    let expected_doc = parse_markdown(expected);
    let plain_doc = parse_markdown(source);
    assert_eq!(document, expected_doc);
    assert_ne!(document, plain_doc);

    let html_opts = HtmlOptions::default();
    let pdf_opts = PdfOptions::default();
    let svg_opts = franken_markdown::svg::SvgOptions::default();

    let rendered_html = render_html_document(&document, &html_opts).unwrap();
    assert_eq!(
        rendered_html,
        render_html_document(&expected_doc, &html_opts).unwrap()
    );
    assert_ne!(
        rendered_html,
        render_html_document(&plain_doc, &html_opts).unwrap()
    );
    assert!(
        rendered_html.contains("“Smart” --- \"Literal\""),
        "{rendered_html}"
    );
    assert!(
        rendered_html.contains("A--B and “quoted” and \"ref\" and 'single' and ... vs …"),
        "{rendered_html}"
    );
    assert!(
        rendered_html.contains("<em>'kept'</em> and ‘curled’"),
        "{rendered_html}"
    );
    assert!(
        rendered_html.contains("alt=\"&quot;alt&quot; --\""),
        "{rendered_html}"
    );
    assert!(rendered_html.contains("--- and —"), "{rendered_html}");
    assert!(rendered_html.contains("\"def\" and a–b"), "{rendered_html}");
    assert!(
        rendered_html.contains("\"note\" and ‘ok’"),
        "{rendered_html}"
    );

    let pdf_bytes = render_pdf_document(&document, &pdf_opts).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));
    assert_eq!(
        pdf_bytes,
        render_pdf_document(&expected_doc, &pdf_opts).unwrap()
    );
    assert_ne!(
        pdf_bytes,
        render_pdf_document(&plain_doc, &pdf_opts).unwrap()
    );

    let epub_bytes = franken_markdown::epub::render_epub(&document, &html_opts).unwrap();
    assert!(epub_bytes.starts_with(b"PK\x03\x04"));
    assert_eq!(
        epub_bytes,
        franken_markdown::epub::render_epub(&expected_doc, &html_opts).unwrap()
    );
    assert_ne!(
        epub_bytes,
        franken_markdown::epub::render_epub(&plain_doc, &html_opts).unwrap()
    );

    let svg_bytes = franken_markdown::svg::render_svg(&document, &svg_opts);
    let svg_text = std::str::from_utf8(&svg_bytes).unwrap();
    assert!(svg_text.contains("<svg"));
    assert_eq!(
        svg_bytes,
        franken_markdown::svg::render_svg(&expected_doc, &svg_opts)
    );
    assert_ne!(
        svg_bytes,
        franken_markdown::svg::render_svg(&plain_doc, &svg_opts)
    );
}
