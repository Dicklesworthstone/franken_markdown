//! Horizontal geometry survives lowering, streaming, and semantic comparison.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::diff::{ChangeKind, diff_documents};
use franken_markdown::{
    Align, Block, Document, HtmlOptions, Inline, Table, TableColumnSpan, TableRowSpan,
    parse_markdown, render_html_document, render_html_document_to_writer, safe_html,
};

fn text(value: &str) -> Vec<Inline> {
    if value.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(value.into())]
    }
}

fn sample() -> Table {
    Table {
        align: vec![Align::Center, Align::Left, Align::Right],
        head: vec![text("Combined"), Vec::new(), text("ID")],
        rows: vec![vec![text("A"), text("Body"), Vec::new()]],
        row_spans: Vec::new(),
        col_spans: vec![
            TableColumnSpan {
                row: 0,
                column: 0,
                span: 2,
            },
            TableColumnSpan {
                row: 1,
                column: 1,
                span: 2,
            },
        ],
    }
}

fn document(table: Table) -> Document {
    Document {
        blocks: vec![Block::Table(table)],
    }
}

fn table(doc: &Document) -> &Table {
    let [Block::Table(table)] = doc.blocks.as_slice() else {
        panic!("expected one table: {doc:?}")
    };
    table
}

fn html(doc: &Document) -> String {
    let options = HtmlOptions {
        custom_css: Some(String::new()),
        ..HtmlOptions::default()
    };
    let expected = render_html_document(doc, &options).unwrap();
    let mut streamed = Vec::new();
    let count = render_html_document_to_writer(doc, &options, &mut streamed).unwrap();
    assert_eq!(streamed, expected.as_bytes());
    assert_eq!(count, expected.len());
    expected
}

#[test]
fn horizontal_html_spans_keep_origins_and_deferred_footer_order() {
    let source = parse_markdown(
        "<table><tfoot><tr><td colspan=3>Footer</td></tr></tfoot>\
         <thead><tr><th colspan=2>Heading</th><th>ID</th></tr></thead>\
         <tbody><tr><td>A</td><td colspan=2>Value</td></tr></tbody></table>",
    );
    let original = source.clone();
    let lowered = safe_html::lower(&source);
    let actual = table(&lowered);
    assert_eq!(actual.head, vec![text("Heading"), vec![], text("ID")]);
    assert_eq!(
        actual.rows,
        vec![
            vec![text("A"), text("Value"), vec![]],
            vec![text("Footer"), vec![], vec![]],
        ]
    );
    assert_eq!(actual.column_count(), 3);
    assert_eq!(
        actual.column_spans().unwrap(),
        &[
            TableColumnSpan {
                row: 0,
                column: 0,
                span: 2,
            },
            TableColumnSpan {
                row: 1,
                column: 1,
                span: 2,
            },
            TableColumnSpan {
                row: 2,
                column: 0,
                span: 3,
            },
        ]
    );
    assert_eq!(safe_html::lower(&lowered).as_ref(), lowered.as_ref());
    assert_eq!(source, original);
}

#[test]
fn omitted_closes_and_sanitized_span_values_preserve_horizontal_geometry() {
    let source = parse_markdown(
        "<table><thead><tr><th colspan='&nbsp;2 '>Heading<th>ID\
         <tbody><tr><td>A<td colspan=2>Value</table>",
    );
    let lowered = safe_html::lower(&source);
    assert_eq!(table(&lowered).col_spans, sample().col_spans);
    assert!(html(&lowered).contains("<th colspan=\"2\" scope=\"colgroup\">Heading</th>"));
}

#[test]
fn vertical_spans_retain_horizontal_geometry_and_share_one_header_row_group() {
    for vertical in ["2", "0"] {
        let source = parse_markdown(&format!(
            "<table><tr><th rowspan={vertical}>Group</th><th colspan=2>Year</th></tr>\
             <tr><th>Left</th><th>Right</th></tr></table>"
        ));
        let lowered = safe_html::lower(&source);
        let actual = table(&lowered);
        assert_eq!(
            actual.col_spans,
            [TableColumnSpan {
                row: 0,
                column: 1,
                span: 2
            }]
        );
        assert_eq!(
            actual.row_spans,
            [TableRowSpan {
                row: 0,
                column: 0,
                span: 2
            }]
        );
        assert_eq!(actual.head, vec![text("Group"), text("Year"), vec![]]);
        assert_eq!(actual.rows, vec![vec![vec![], text("Left"), text("Right")]]);
        let rendered = html(&lowered);
        assert!(rendered.contains("<th rowspan=\"2\">Group</th>"));
        assert!(rendered.contains("<th colspan=\"2\" scope=\"colgroup\">Year</th>"));
        assert!(!rendered.contains("<thead>"));
        assert!(!rendered.contains("<td></td>"));
    }
}

#[test]
fn string_and_streaming_html_emit_each_merged_origin_once() {
    let output = html(&document(sample()));
    assert!(output.contains("<tr><th colspan=\"2\" scope=\"colgroup\" style=\"text-align:center\">Combined</th><th style=\"text-align:right\">ID</th></tr>"));
    assert!(output.contains("<tr><td style=\"text-align:center\">A</td><td colspan=\"2\" style=\"text-align:left\">Body</td></tr>"));
    assert_eq!(output.matches("colspan=\"2\"").count(), 2);
    assert!(!output.contains("<td></td>"));
}

#[test]
fn invalid_span_metadata_never_hides_cells_or_changes_rectangular_html() {
    let invalid = [
        vec![TableColumnSpan {
            row: 0,
            column: 0,
            span: 0,
        }],
        vec![TableColumnSpan {
            row: 0,
            column: 0,
            span: 1,
        }],
        vec![TableColumnSpan {
            row: 0,
            column: 0,
            span: usize::MAX,
        }],
        vec![TableColumnSpan {
            row: 0,
            column: usize::MAX,
            span: 2,
        }],
        vec![TableColumnSpan {
            row: usize::MAX,
            column: 0,
            span: 2,
        }],
        vec![TableColumnSpan {
            row: 0,
            column: 1,
            span: 2,
        }],
        vec![
            TableColumnSpan {
                row: 0,
                column: 0,
                span: 2,
            },
            TableColumnSpan {
                row: 0,
                column: 1,
                span: 2,
            },
        ],
        sample().col_spans.into_iter().rev().collect(),
    ];
    for spans in invalid {
        let mut actual = sample();
        actual.col_spans = spans;
        assert!(actual.column_spans().is_none(), "{actual:?}");
        let mut rectangular = actual.clone();
        rectangular.col_spans.clear();
        assert_eq!(html(&document(actual)), html(&document(rectangular)));
    }
    let mut actual = sample();
    actual.head[1] = text("Must survive");
    let output = html(&document(actual));
    assert!(output.contains("Must survive"));
    assert!(!output.contains("colspan="));
}

#[test]
fn a_geometry_only_change_is_a_semantic_table_change() {
    let merged = sample();
    let mut rectangular = merged.clone();
    rectangular.col_spans.clear();
    let report = diff_documents(&document(rectangular), &document(merged));
    assert!(!report.identical);
    assert_eq!(report.changes.len(), 1);
    assert_eq!(report.changes[0].kind, ChangeKind::TableChanged);
}

#[test]
fn inline_lowering_and_endnotes_keep_the_merged_cell() {
    let mut value = sample();
    value.head[0] = vec![Inline::Html("<em>Combined</em>".into())];
    value.rows[0][1].push(Inline::FootnoteRef {
        id: "evidence".into(),
    });
    let mut source = document(value);
    source.blocks.push(Block::FootnoteDefinition {
        id: "evidence".into(),
        blocks: vec![Block::Paragraph(text("Evidence text"))],
    });
    let original = source.clone();
    let lowered = safe_html::lower(&source);
    let Block::Table(value) = &lowered.blocks[0] else {
        panic!("expected table")
    };
    assert_eq!(value.col_spans, sample().col_spans);
    assert_eq!(value.head[0], vec![Inline::Emphasis(text("Combined"))]);
    let output = html(&lowered);
    assert_eq!(output.matches("colspan=\"2\"").count(), 2);
    assert!(output.contains("Evidence text"));
    assert_eq!(source, original);
}

#[test]
fn lowering_does_not_reactivate_geometry_that_covered_nonempty_source() {
    let mut value = sample();
    value.head[1] = vec![Inline::Html("<span></span>".into())];
    assert!(value.column_spans().is_none());
    let doc = document(value);
    let lowered = safe_html::lower(&doc);
    assert!(table(&lowered).head[1].is_empty());
    assert!(table(&lowered).col_spans.is_empty());
    assert!(!html(&lowered).contains("colspan="));
}

#[test]
fn financial_marker_spellings_in_merged_tables_remain_authored_rows() {
    let mut value = sample();
    value.align[1] = Align::Decimal;
    value.rows.push(vec![text("---"), text("==="), vec![]]);
    let output = html(&document(value));
    assert!(output.contains(">---</td>"));
    assert!(output.contains(">===</td>"));
    assert!(!output.contains("fmd-financial-table"));
}
