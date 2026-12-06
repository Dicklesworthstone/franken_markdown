//! Merged-cell geometry is checked against final glyphs and painted grid rules.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::super::{Block, Document, SvgOptions, render_svg_with_diagnostics};
use super::*;

fn text(value: &str) -> Vec<Inline> {
    vec![Inline::Text(value.to_owned())]
}

fn sample() -> Table {
    Table {
        align: vec![Align::Center, Align::Left, Align::Right],
        head: vec![text("Merged heading"), Vec::new(), text("ID")],
        rows: vec![vec![text("A"), text("B"), text("C")]],
        col_spans: vec![TableColumnSpan {
            row: 0,
            column: 0,
            span: 2,
        }],
    }
}

fn header_bounds(p: &Poster) -> (f64, f64) {
    p.ops
        .iter()
        .find_map(|op| match op {
            Op::Rect {
                y,
                h,
                fill: Ink::BgSubtle,
                ..
            } => Some((*y, y + h)),
            _ => None,
        })
        .unwrap()
}

#[test]
fn merged_svg_header_uses_both_columns_and_omits_its_interior_border() {
    let table = sample();
    let mut poster = Poster::new(&SvgOptions::default());
    poster.table(&table, 20.0, 320.0);
    let (top, header_bottom) = header_bounds(&poster);
    let boundaries: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule { x1, x2, y1, y2, .. } if x1 == x2 => Some((*x1, *y1, *y2)),
            _ => None,
        })
        .collect();
    let first = boundaries
        .iter()
        .map(|&(x, _, _)| x)
        .min_by(f64::total_cmp)
        .unwrap();
    let second = boundaries
        .iter()
        .map(|&(x, _, _)| x)
        .max_by(f64::total_cmp)
        .unwrap();
    assert!(first < second);
    assert!(
        boundaries
            .iter()
            .filter(|&&(x, _, _)| x == first)
            .all(|&(_, y, _)| y == header_bottom)
    );
    assert!(
        boundaries
            .iter()
            .any(|&(x, y, bottom)| x == second && y == top && bottom == header_bottom)
    );
    let merged: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Glyph { x, y, .. } if *y > top && *y < header_bottom && *x < second => {
                Some((*x, *y))
            }
            _ => None,
        })
        .collect();
    assert!(!merged.is_empty());
    assert!(
        merged.iter().all(|&(_, y)| y == merged[0].1),
        "the combined cell fits its heading on one line"
    );
    assert!(merged.iter().any(|&(x, _)| x < first));
    assert!(
        merged.iter().any(|&(x, _)| x > first),
        "heading uses the physical width on both sides of the omitted boundary"
    );
    assert!(poster.warnings.is_empty());
}

#[test]
fn svg_body_spans_keep_links_and_rich_content_once() {
    let mut table = sample();
    table.col_spans.push(TableColumnSpan {
        row: 1,
        column: 1,
        span: 2,
    });
    table.rows[0] = vec![
        text("A"),
        vec![Inline::Link {
            dest: "https://example.com/details".to_owned(),
            title: None,
            content: vec![Inline::Strong(text("Merged link"))],
        }],
        Vec::new(),
    ];
    let doc = Document {
        blocks: vec![Block::Table(table)],
    };
    let first = render_svg_with_diagnostics(&doc, &SvgOptions::default());
    let second = render_svg_with_diagnostics(&doc, &SvgOptions::default());
    assert_eq!(first, second);
    assert!(first.2.is_empty(), "{:?}", first.2);
    let svg = String::from_utf8(first.0).unwrap();
    assert_eq!(
        svg.matches("href=\"https://example.com/details\"").count(),
        1
    );
    assert_eq!(svg.matches("aria-label=\"Merged link\"").count(), 1);
}

#[test]
fn invalid_svg_span_metadata_preserves_the_rectangular_projection() {
    let mut invalid = sample();
    invalid.head[1] = text("Must survive");
    let mut rectangular = invalid.clone();
    rectangular.col_spans.clear();
    let render = |table| {
        render_svg_with_diagnostics(
            &Document {
                blocks: vec![Block::Table(table)],
            },
            &SvgOptions::default(),
        )
    };
    assert_eq!(render(invalid), render(rectangular));
}

#[test]
fn panelled_svg_tables_keep_readable_rectangles_with_a_span_fallback_diagnostic() {
    let mut table = sample();
    table.align.resize(16, Align::Left);
    table.head.resize_with(16, || text("Header"));
    table.rows[0].resize_with(16, || text("Body"));
    let mut poster = Poster::new(&SvgOptions::default());
    poster.table(&table, 20.0, 120.0);
    assert_eq!(
        poster
            .warnings
            .iter()
            .filter(|warning| warning.code == "svg_table_span_fallback")
            .count(),
        1
    );
    assert!(
        poster
            .ops
            .iter()
            .filter(|op| matches!(
                op,
                Op::Rect {
                    fill: Ink::BgSubtle,
                    ..
                }
            ))
            .count()
            > 1
    );
    let mut rectangular = table;
    rectangular.col_spans.clear();
    let mut expected = Poster::new(&SvgOptions::default());
    expected.table(&rectangular, 20.0, 120.0);
    let height = poster.y + 20.0;
    let actual = poster.emit(height);
    let expected = expected.emit(height);
    assert_eq!(
        actual.0, expected.0,
        "fallback preserves complete ordinary panel paint"
    );
    assert_eq!(actual.1, expected.1);
}
