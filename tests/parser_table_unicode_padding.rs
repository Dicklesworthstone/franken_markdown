//! Table syntax must not consume authored Unicode spacing or neighboring prose.
//!
//! Expectations were checked against cmarkgfm 2025.10.22 and the table grammar
//! in github/cmark-gfm at 7fe8904ee31fa24b772ae565c4908b1394850de6
//! (extensions/ext_scanners.re, extensions/table.c, src/cmark_ctype.c).
//! The external parser is an independent development oracle, not a dependency.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::parse::{destination_spans_with_profile, reference_label_spans_with_profile};
use franken_markdown::{
    Block, Document, HtmlOptions, Inline, Profile, SourceOrigin, SourceSpan, Table,
    TextSelectionRange, parse_markdown_profiled_with_profile,
    parse_markdown_spanned_profiled_with_profile, parse_markdown_spanned_with_profile,
    parse_markdown_with_profile,
};

const PROFILES: [Option<Profile>; 3] = [None, Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus)];

const UNICODE_SPACING: &[char] = &[
    '\u{0085}', '\u{00a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}',
    '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}',
    '\u{202f}', '\u{205f}', '\u{3000}',
];

fn document(source: &str, profile: Option<Profile>) -> Document {
    let parsed = parse_markdown_with_profile(source, profile);
    assert_eq!(
        parse_markdown_profiled_with_profile(source, profile).document,
        parsed
    );
    assert_eq!(
        parse_markdown_spanned_with_profile(source, profile).to_document(),
        parsed
    );
    assert_eq!(
        parse_markdown_spanned_profiled_with_profile(source, profile)
            .document
            .to_document(),
        parsed
    );
    parsed
}

fn text(value: &str) -> Inline {
    Inline::Text(value.into())
}

fn table(document: &Document) -> &Table {
    let [Block::Table(table)] = &document.blocks[..] else {
        panic!("expected one table: {document:?}");
    };
    table
}

fn fragment(document: &Document) -> String {
    franken_markdown::html::render_fragment(&document.blocks, &HtmlOptions::default())
}

#[test]
fn unicode_spacing_cannot_turn_delimiter_shaped_prose_into_a_table() {
    for profile in PROFILES {
        for &space in UNICODE_SPACING {
            for cell in [
                format!("{space}---"),
                format!("---{space}"),
                format!("{space}:---:{space}"),
            ] {
                let delimiter = format!("| {cell} | --- |");
                let source =
                    format!("| Name | Value |\n{delimiter}\nkept | visible | IMPORTANT CONTENT\n");
                let parsed = document(&source, profile);
                assert_eq!(
                    parsed.blocks,
                    [Block::Paragraph(vec![
                        text("| Name | Value |"),
                        Inline::SoftBreak,
                        text(&delimiter),
                        Inline::SoftBreak,
                        text("kept | visible | IMPORTANT CONTENT"),
                    ])],
                    "{source:?}"
                );
                assert!(fragment(&parsed).contains("IMPORTANT CONTENT"));
            }
        }
    }
}

#[test]
fn invalid_unicode_delimiters_do_not_expose_paragraph_definitions_or_hide_links() {
    for profile in PROFILES {
        for &space in UNICODE_SPACING {
            let delimiter = format!("| {space}--- | --- |");
            let source = format!(
                "| Name | Value |\n{delimiter}\nkept | visible | [critical](/critical)\n[shadow]: /phantom\n\n[shadow] [real]\n\n[real]: /real\n"
            );
            let parsed = document(&source, profile);
            let html = fragment(&parsed);
            assert!(!html.contains("<table"), "{source:?}");
            assert!(html.contains("href=\"/critical\""), "{html}");
            assert!(html.contains("[shadow]: /phantom"), "{html}");
            assert!(!html.contains("href=\"/phantom\""), "{html}");
            assert!(html.contains("href=\"/real\""), "{html}");
            let spans = destination_spans_with_profile(&source, profile);
            assert_eq!(
                spans
                    .iter()
                    .map(|span| span.dest.as_str())
                    .collect::<Vec<_>>(),
                ["/critical", "/real"]
            );
            for span in spans {
                assert_eq!(&source[span.range], span.dest);
            }
            let labels = reference_label_spans_with_profile(&source, profile);
            assert_eq!(labels.len(), 2, "{source:?}: {labels:?}");
            assert!(labels.iter().all(|label| label.key == "real"));
        }
    }
}

#[test]
fn unicode_spacing_remains_content_in_plain_and_scanned_table_cells() {
    for profile in PROFILES {
        for &space in UNICODE_SPACING {
            for other in ["plain", r"a\|b", "`code`"] {
                let source = format!(
                    "| {space}Name{space} | {other} |\n| --- | --- |\n| {space}value{space} | {other} |\n| {space} | {other} |\n"
                );
                let parsed = document(&source, profile);
                let table = table(&parsed);
                assert_eq!(
                    table.head[0],
                    [text(&format!("{space}Name{space}"))],
                    "{source:?}"
                );
                assert_eq!(
                    table.rows[0][0],
                    [text(&format!("{space}value{space}"))],
                    "{source:?}"
                );
                assert_eq!(table.rows[1][0], [text(&space.to_string())], "{source:?}");
                let html = fragment(&parsed);
                assert!(
                    html.contains(&format!(">{space}Name{space}</th>")),
                    "{source:?}: {html}"
                );
                assert!(
                    html.contains(&format!(">{space}value{space}</td>")),
                    "{source:?}: {html}"
                );
            }
        }
    }
}

#[test]
fn unpiped_final_cells_retain_unicode_spacing_and_exact_destination_ranges() {
    for profile in PROFILES {
        for newline in ["\n", "\r\n", "\r"] {
            let source = "\u{feff}Name | \u{00a0}数値\u{3000}\n--- | ---\nrow | \u{202f}[图](<图.md#β>)\u{00a0}\n".replace('\n', newline);
            let parsed = document(&source, profile);
            let table = table(&parsed);
            assert_eq!(table.head[1], [text("\u{00a0}数値\u{3000}")]);
            assert_eq!(
                table.rows[0][1],
                [
                    text("\u{202f}"),
                    Inline::Link {
                        dest: "图.md#β".into(),
                        title: None,
                        content: vec![text("图")]
                    },
                    text("\u{00a0}"),
                ]
            );
            let spans = destination_spans_with_profile(&source, profile);
            assert_eq!(spans.len(), 1);
            assert_eq!(&source[spans[0].range.clone()], "<图.md#β>");
            assert_eq!(spans[0].dest, "图.md#β");
            let spanned = parse_markdown_spanned_with_profile(&source, profile);
            assert!(
                spanned.blocks[0]
                    .span
                    .slice(&source)
                    .unwrap()
                    .ends_with('\u{00a0}')
            );
        }
    }
}

#[test]
fn source_projection_preserves_the_exact_unicode_edges_of_each_cell() {
    for profile in PROFILES {
        for newline in ["\n", "\r\n", "\r"] {
            let source = "\u{feff}| \u{00a0}Head\u{00a0} | a\\|b |\n| --- | --- |\n| \u{202f}Value\u{3000} | [go](/réel) |\n".replace('\n', newline);
            let parsed = parse_markdown_spanned_with_profile(&source, profile);
            let map = parsed.source_map(&source).unwrap();
            for cell in ["\u{00a0}Head\u{00a0}", "\u{202f}Value\u{3000}"] {
                let rendered_start = map.rendered_text().find(cell).unwrap();
                let selection =
                    TextSelectionRange::new(rendered_start, rendered_start + cell.len());
                let source_start = source.find(cell).unwrap();
                let ranges = map.copy_exact_source_ranges(selection).unwrap();
                assert_eq!(ranges.len(), 1);
                assert_eq!(ranges[0].origin, SourceOrigin::Primary);
                assert_eq!(
                    ranges[0].span,
                    SourceSpan::new(source_start, source_start + cell.len())
                );
                assert_eq!(
                    map.copy_exact_source_slices(selection, &source).unwrap(),
                    [cell]
                );
            }
        }
    }
}

#[test]
fn rejected_unicode_table_keeps_container_laziness_and_original_source_ownership() {
    for profile in PROFILES {
        let body = "| Name | Value |\n| \u{00a0}--- | --- |\nkept | visible | IMPORTANT CONTENT";
        for source in [
            format!(
                "> {}\noutside [guide](/guide)\n",
                body.replace('\n', "\n> ")
            ),
            format!(
                "- {}\noutside [guide](/guide)\n",
                body.replace('\n', "\n  ")
            ),
            format!(
                "> - {}\noutside [guide](/guide)\n",
                body.replace('\n', "\n>   ")
            ),
        ] {
            let parsed = document(&source, profile);
            assert_eq!(parsed.blocks.len(), 1, "{source:?}: {parsed:?}");
            let mut blocks = &parsed.blocks[..];
            loop {
                match blocks {
                    [Block::BlockQuote(children)] => blocks = children,
                    [Block::List(list)] => {
                        assert_eq!(list.items.len(), 1);
                        blocks = &list.items[0].blocks;
                    }
                    [Block::Paragraph(inlines)] => {
                        assert_eq!(
                            inlines.last(),
                            Some(&Inline::Link {
                                dest: "/guide".into(),
                                title: None,
                                content: vec![text("guide")],
                            })
                        );
                        break;
                    }
                    other => panic!("expected one nested paragraph: {source:?}: {other:?}"),
                }
            }
            let spans = destination_spans_with_profile(&source, profile);
            assert_eq!(spans.len(), 1);
            assert_eq!(&source[spans[0].range.clone()], "/guide");
            assert!(fragment(&parsed).contains("IMPORTANT CONTENT"));
        }
    }
}

#[test]
fn ascii_table_padding_and_literal_cell_controls_follow_their_separate_rules() {
    for profile in PROFILES {
        for spelling in ["Value", r"Val\!ue"] {
            let source = format!(
                "| \u{000b}Name\u{000b} | \u{000c}{spelling}\u{000c} |\n| \u{000b}---\u{000b} | \u{000c}---\u{000c} |\u{000b}\u{000c}\n| \u{000b}Row\u{000b} | \u{000c}{spelling}\u{000c} |\u{000b}\u{000c}\n"
            );
            let parsed = document(&source, profile);
            let table = table(&parsed);
            let value = if spelling == "Value" {
                "Value"
            } else {
                "Val!ue"
            };
            assert_eq!(table.head[0], [text("Name\u{000b}")]);
            assert_eq!(table.head[1], [text(&format!("{value}\u{000c}"))]);
            assert_eq!(table.rows[0][0], [text("Row\u{000b}")]);
            assert_eq!(table.rows[0][1], [text(&format!("{value}\u{000c}"))]);
            assert_eq!(table.rows[0].len(), 2);
        }
    }
}

#[test]
fn raw_and_entity_encoded_unicode_spacing_have_identical_document_semantics() {
    for profile in PROFILES {
        let raw = "| \u{00a0}Name\u{00a0} | Value |\n| --- | --- |\n| \u{202f}123\u{202f} | \u{3000}字\u{3000} |\n";
        let encoded = "| &#160;Name&#160; | Value |\n| --- | --- |\n| &#8239;123&#8239; | &#12288;字&#12288; |\n";
        let parsed = document(raw, profile);
        let expected = document(encoded, profile);
        assert_eq!(parsed, expected);
        assert_eq!(fragment(&parsed), fragment(&expected));
    }
}
