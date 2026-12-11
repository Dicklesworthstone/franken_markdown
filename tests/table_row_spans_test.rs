//! Shared merged rectangles preserve origin ownership and complete source text.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::diff::{ChangeKind, diff_documents};
use franken_markdown::{
    Align, Block, Document, HtmlOptions, Inline, Table, TableCellSpan, TableColumnSpan,
    TableRowSpan, parse_markdown, render_html_document, render_html_document_to_writer, safe_html,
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
        align: vec![Align::Left; 4],
        head: vec![text("Group"), text("Year"), vec![], text("ID")],
        rows: vec![
            vec![vec![], text("Left"), text("Right"), text("Key")],
            vec![text("First"), text("Combined"), vec![], text("A")],
            vec![text("Second"), vec![], vec![], text("B")],
        ],
        col_spans: vec![
            TableColumnSpan {
                row: 0,
                column: 1,
                span: 2,
            },
            TableColumnSpan {
                row: 2,
                column: 1,
                span: 2,
            },
        ],
        row_spans: vec![
            TableRowSpan {
                row: 0,
                column: 0,
                span: 2,
            },
            TableRowSpan {
                row: 2,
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

fn html(table: Table) -> String {
    let document = document(table);
    let options = HtmlOptions {
        custom_css: Some(String::new()),
        ..HtmlOptions::default()
    };
    let expected = render_html_document(&document, &options).unwrap();
    let mut streamed = Vec::new();
    let count = render_html_document_to_writer(&document, &options, &mut streamed).unwrap();
    assert_eq!(streamed, expected.as_bytes());
    assert_eq!(count, expected.len());
    expected
}

#[test]
fn paired_extents_are_one_rectangle_and_cursor_preserves_each_owner() {
    let table = sample();
    let spans = table.spans().unwrap();
    let rectangles: Vec<_> = spans.rectangles().collect();
    assert_eq!(
        rectangles,
        [
            TableCellSpan {
                row: 0,
                column: 0,
                row_span: 2,
                column_span: 1
            },
            TableCellSpan {
                row: 0,
                column: 1,
                row_span: 1,
                column_span: 2
            },
            TableCellSpan {
                row: 2,
                column: 1,
                row_span: 2,
                column_span: 2
            },
        ]
    );
    let mut cursor = spans.cursor();
    cursor.advance_to(1);
    assert_eq!(cursor.cell(0), rectangles[0]);
    assert_eq!(
        cursor.cell(1),
        TableCellSpan {
            row: 1,
            column: 1,
            row_span: 1,
            column_span: 1
        }
    );
    cursor.advance_to(3);
    assert_eq!(cursor.cell(1), rectangles[2]);
    assert_eq!(cursor.cell(2), rectangles[2]);
    assert_eq!(cursor.cell(0).row, 3);
    cursor.advance_to(0);
    assert_eq!(cursor.cell(0), rectangles[0]);
    assert_eq!(cursor.cell(2), rectangles[1]);
    cursor.advance_to(4);
    assert_eq!(
        cursor.cell(1),
        TableCellSpan {
            row: 4,
            column: 1,
            row_span: 1,
            column_span: 1
        }
    );
}

#[test]
fn html_emits_each_rectangle_once_in_valid_row_groups() {
    let table = sample();
    let output = html(table);
    assert!(!output.contains("<thead>"));
    assert_eq!(output.matches("<tbody>").count(), 1);
    assert_eq!(output.matches("rowspan=\"2\"").count(), 2);
    assert_eq!(output.matches("colspan=\"2\"").count(), 2);
    assert!(
        output.contains("<td colspan=\"2\" rowspan=\"2\" style=\"text-align:left\">Combined</td>")
    );
    assert_eq!(output.matches("Combined").count(), 1);
    assert_eq!(output.matches("<th").count(), 3);
    assert_eq!(output.matches("<td").count(), 8);
    assert!(!output.contains("></td>"));

    let mut body_only = sample();
    body_only.row_spans.remove(0);
    let output = html(body_only);
    assert!(output.contains("<thead>"));
    assert!(output.contains("</thead>\n<tbody>"));
    assert_eq!(output.matches("rowspan=\"2\"").count(), 1);
}

#[test]
fn invalid_vertical_metadata_rejects_both_dimensions_without_hiding_text() {
    let invalid = [
        vec![TableRowSpan {
            row: 0,
            column: 0,
            span: 0,
        }],
        vec![TableRowSpan {
            row: 0,
            column: 0,
            span: 1,
        }],
        vec![TableRowSpan {
            row: 0,
            column: 0,
            span: usize::MAX,
        }],
        vec![TableRowSpan {
            row: usize::MAX,
            column: 0,
            span: 2,
        }],
        vec![TableRowSpan {
            row: 0,
            column: usize::MAX,
            span: 2,
        }],
        vec![TableRowSpan {
            row: 3,
            column: 0,
            span: 2,
        }],
        vec![
            TableRowSpan {
                row: 0,
                column: 0,
                span: 2
            };
            2
        ],
        sample().row_spans.into_iter().rev().collect(),
    ];
    for rows in invalid {
        let mut table = sample();
        table.row_spans = rows;
        assert!(table.spans().is_none(), "{table:?}");
        assert!(table.column_spans().is_none());
        assert!(table.row_spans().is_none());
        let mut rectangular = table.clone();
        rectangular.col_spans.clear();
        rectangular.row_spans.clear();
        assert_eq!(html(table), html(rectangular));
    }
    let mut table = sample();
    table.rows[2][2] = text("Covered text must survive");
    let output = html(table);
    assert!(output.contains("Covered text must survive"));
    assert!(!output.contains("rowspan="));
    assert!(!output.contains("colspan="));
}

#[test]
fn overlap_and_missing_covered_slots_are_rejected_even_without_visible_text() {
    let mut table = sample();
    // Both rectangles cover this empty owner; text-only checks cannot detect it.
    table.col_spans.push(TableColumnSpan {
        row: 3,
        column: 1,
        span: 2,
    });
    assert!(table.spans().is_none());
    let mut table = sample();
    table.row_spans.push(TableRowSpan {
        row: 3,
        column: 2,
        span: 2,
    });
    table.rows.push(vec![vec![], vec![], vec![], vec![]]);
    assert!(table.spans().is_none());
    let mut table = sample();
    table.rows[2].truncate(2);
    assert!(table.spans().is_none());
    let mut table = sample();
    table.col_spans[1].span = usize::MAX;
    assert!(table.spans().is_none());
}

#[test]
fn lowering_cannot_reactivate_a_rowspan_after_removing_an_empty_html_wrapper() {
    let mut table = sample();
    table.rows[2][2] = vec![Inline::Html("<span></span>".into())];
    assert!(table.spans().is_none());
    let source = document(table);
    let lowered = safe_html::lower(&source);
    let Block::Table(table) = &lowered.blocks[0] else {
        panic!("table expected")
    };
    assert!(table.rows[2][2].is_empty());
    assert!(table.col_spans.is_empty());
    assert!(table.row_spans.is_empty());
}

#[test]
fn vertical_geometry_changes_semantic_diff_without_changing_source_words() {
    let merged = sample();
    let mut rectangular = merged.clone();
    rectangular.row_spans.clear();
    let report = diff_documents(&document(rectangular), &document(merged));
    assert!(!report.identical);
    assert_eq!(report.changes.len(), 1);
    assert_eq!(report.changes[0].kind, ChangeKind::TableChanged);
}

#[test]
fn rowspans_keep_financial_marker_rows_and_resolve_deferred_footers() {
    let source = parse_markdown(
        "<table><tfoot><tr><td rowspan=0>Footer<td>A<tr><td>B</tfoot>\
         <thead><tr><th>Label<th>Value</thead><tbody><tr><td rowspan=0>Body<td>1\
         <tr><td>---</tbody></table>",
    );
    let lowered = safe_html::lower(&source);
    let Block::Table(table) = &lowered.blocks[0] else {
        panic!("table expected")
    };
    assert_eq!(
        table.row_spans,
        [
            TableRowSpan {
                row: 1,
                column: 0,
                span: 2
            },
            TableRowSpan {
                row: 3,
                column: 0,
                span: 2
            },
        ]
    );
    let mut table = table.clone();
    table.align[1] = Align::Decimal;
    let output = html(table);
    assert!(output.contains(">---</td>"));
    assert!(!output.contains("fmd-financial-table"));
    assert_eq!(output.matches("rowspan=\"2\"").count(), 2);
    assert!(output.find("Body").unwrap() < output.find("Footer").unwrap());
}
