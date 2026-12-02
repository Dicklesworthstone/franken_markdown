//! Malformed table delimiters must preserve prose and source ownership.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::parse::{destination_spans, reference_label_spans};
use franken_markdown::{
    Align, Block, Document, Inline, parse_markdown, parse_markdown_profiled, parse_markdown_spanned,
};

const INVALID_DELIMITERS: &[&str] = &[
    "| --- | |",
    "| | --- |",
    "| --- ||",
    "|| --- |",
    "| ::--- | --- |",
    "| ---:: | --- |",
    "| :---:: | --- |",
    "| ::---: | --- |",
    "| ::---:: | --- |",
];

fn document(source: &str) -> Document {
    let document = parse_markdown(source);
    assert_eq!(parse_markdown_profiled(source).document, document);
    assert_eq!(parse_markdown_spanned(source).to_document(), document);
    document
}

fn text(value: &str) -> Inline {
    Inline::Text(value.into())
}

fn link(label: &str, destination: &str) -> Inline {
    Inline::Link {
        dest: destination.into(),
        title: None,
        content: vec![text(label)],
    }
}

#[test]
fn malformed_delimiter_rows_do_not_discard_extra_pipe_separated_prose() {
    // https://github.github.com/gfm/#tables-extension-: every delimiter cell
    // contains hyphens and at most one alignment colon at either edge.
    for delimiter in INVALID_DELIMITERS {
        let source = format!("| Name | Value |\n{delimiter}\nkept | visible | IMPORTANT CONTENT\n");
        assert_eq!(
            document(&source).blocks,
            [Block::Paragraph(vec![
                text("| Name | Value |"),
                Inline::SoftBreak,
                text(delimiter),
                Inline::SoftBreak,
                text("kept | visible | IMPORTANT CONTENT"),
            ])],
            "{source:?}"
        );
    }
}

#[test]
fn malformed_tables_cannot_promote_paragraph_text_into_reference_definitions() {
    for delimiter in INVALID_DELIMITERS {
        let source = format!(
            "| Name | Value |\n{delimiter}\nkept | visible | [critical](/critical)\n[shadow]: /phantom\n\n[shadow] [real]\n\n[real]: /real\n"
        );
        assert_eq!(
            document(&source).blocks,
            [
                Block::Paragraph(vec![
                    text("| Name | Value |"),
                    Inline::SoftBreak,
                    text(delimiter),
                    Inline::SoftBreak,
                    text("kept | visible | "),
                    link("critical", "/critical"),
                    Inline::SoftBreak,
                    text("[shadow]: /phantom"),
                ]),
                Block::Paragraph(vec![text("[shadow] "), link("real", "/real")]),
            ],
            "{source:?}"
        );
        let spans = destination_spans(&source);
        assert_eq!(
            spans
                .iter()
                .map(|span| span.dest.as_str())
                .collect::<Vec<_>>(),
            ["/critical", "/real"],
            "{source:?}: {spans:?}"
        );
        for span in spans {
            assert_eq!(&source[span.range], span.dest);
        }
        let labels = reference_label_spans(&source);
        assert_eq!(labels.len(), 2, "{source:?}: {labels:?}");
        assert!(labels.iter().all(|label| label.key == "real"));
    }
}

#[test]
fn malformed_tables_leave_nested_paragraphs_open_for_lazy_continuations() {
    for delimiter in INVALID_DELIMITERS {
        let body = format!("| Name | Value |\n{delimiter}\nkept | visible | IMPORTANT CONTENT");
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
            let document = document(&source);
            assert_eq!(document.blocks.len(), 1, "{source:?}: {document:?}");
            let mut blocks = &document.blocks;
            loop {
                match &blocks[..] {
                    [Block::BlockQuote(children)] => blocks = children,
                    [Block::List(list)] => {
                        assert_eq!(list.items.len(), 1);
                        blocks = &list.items[0].blocks;
                    }
                    [Block::Paragraph(_)] => break,
                    other => panic!("expected one nested paragraph: {source:?}: {other:?}"),
                }
            }
            assert_eq!(
                blocks,
                &[Block::Paragraph(vec![
                    text("| Name | Value |"),
                    Inline::SoftBreak,
                    text(delimiter),
                    Inline::SoftBreak,
                    text("kept | visible | IMPORTANT CONTENT"),
                    Inline::SoftBreak,
                    text("outside "),
                    link("guide", "/guide"),
                ])],
                "{source:?}"
            );
            let spans = destination_spans(&source);
            assert_eq!(spans.len(), 1);
            assert_eq!(&source[spans[0].range.clone()], "/guide");
        }
    }
}

#[test]
fn rejected_unicode_crlf_table_keeps_exact_paragraph_and_destination_spans() {
    let body = "| Élément | 数值 |\r\n| --- | ::--- |\r\nkept | visible | [图](<图.md>)";
    let source = format!("\u{feff}{body}\r\n\r\n# After\r\n");
    let document = document(&source);
    assert!(matches!(
        &document.blocks[..],
        [Block::Paragraph(_), Block::Heading { .. }]
    ));
    let spanned = parse_markdown_spanned(&source);
    assert_eq!(spanned.blocks[0].span.slice(&source), Some(body));
    assert_eq!(spanned.blocks[1].span.slice(&source), Some("# After"));
    let spans = destination_spans(&source);
    assert_eq!(spans.len(), 1);
    assert_eq!(&source[spans[0].range.clone()], "<图.md>");
    assert_eq!(spans[0].dest, "图.md");
}

#[test]
fn rejected_table_after_reference_prefix_retains_prose_and_later_links() {
    let source = "[real]: /target\n| Name | Value |\n| --- | |\nkept | visible | [real]\n";
    assert_eq!(
        document(source).blocks,
        [Block::Paragraph(vec![
            text("| Name | Value |"),
            Inline::SoftBreak,
            text("| --- | |"),
            Inline::SoftBreak,
            text("kept | visible | "),
            link("real", "/target"),
        ])]
    );
    let labels = reference_label_spans(source);
    assert_eq!(labels.len(), 2);
    assert!(labels.iter().all(|label| label.key == "real"));
}

#[test]
fn valid_one_hyphen_alignment_cells_and_financial_columns_stay_tables() {
    for (source, expected) in [
        (
            "| Plain | Left | Center | Right |\n| - | :- | :-: | -: |\n| a | b | c | d |\n",
            vec![Align::None, Align::Left, Align::Center, Align::Right],
        ),
        (
            "| Item | Amount |\n| --- | ---. |\n| Price | 12.50 |\n",
            vec![Align::None, Align::Decimal],
        ),
        (
            "| | Value |\n| --- | --- |\n| | 12 |\n",
            vec![Align::None, Align::None],
        ),
    ] {
        let document = document(source);
        let [Block::Table(table)] = &document.blocks[..] else {
            panic!("valid table was rejected: {source:?}: {document:?}");
        };
        assert_eq!(table.align, expected);
        assert_eq!(table.rows.len(), 1);
    }
}

#[test]
fn a_bad_table_does_not_prevent_a_later_valid_table() {
    let source = "| First | Value |\n| --- | |\nkeep | this | text\n\n| Next | Value |\n| :- | -: |\n| a | b |\n";
    let document = document(source);
    assert!(matches!(
        &document.blocks[..],
        [Block::Paragraph(_), Block::Table(_)]
    ));
    assert_eq!(
        document.blocks[0],
        Block::Paragraph(vec![
            text("| First | Value |"),
            Inline::SoftBreak,
            text("| --- | |"),
            Inline::SoftBreak,
            text("keep | this | text"),
        ])
    );
}
