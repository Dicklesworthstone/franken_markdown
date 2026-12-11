//! Final row positions, glyphs and grid rules for vertical table owners.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::super::{Block, SvgOptions};
use super::*;
use franken_markdown::{TableRowSpan, parse_markdown, safe_html};

fn lowered(source: &str) -> Table {
    let document = parse_markdown(source);
    let normalized = safe_html::lower(&document);
    let Block::Table(table) = &normalized.blocks[0] else {
        panic!("expected a lowered table");
    };
    assert!(!table.row_spans.is_empty());
    table.clone()
}

fn painted_text(poster: &Poster) -> String {
    poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Glyph { slot, gid, .. } => Some(
                ('!'..='~')
                    .find(|ch| poster.font_for_slot(*slot).unwrap().glyph_index(*ch) == *gid)
                    .unwrap(),
            ),
            _ => None,
        })
        .collect()
}

#[test]
fn svg_combined_spans_own_one_cell_and_suppress_both_interior_boundaries() {
    let table = lowered(
        "<table><tr><th>A</th><th>B</th><th>C</th></tr>\
         <tr><td rowspan=2 colspan=2>MERGED</td><td>X</td></tr>\
         <tr><td>Y</td></tr></table>\n",
    );
    let mut poster = Poster::new(&SvgOptions::default());
    poster.table(&table, 20.0, 320.0);
    assert_eq!(painted_text(&poster), "ABCMERGEDXY");
    let mut verticals: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule { x1, y1, x2, y2, .. } if x1 == x2 => Some((*x1, *y1, *y2)),
            _ => None,
        })
        .collect();
    verticals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let first = verticals[0].0;
    let second = verticals.last().unwrap().0;
    assert!(first < second);
    let header_bottom = verticals
        .iter()
        .filter(|&&(x, _, _)| x == first)
        .map(|&(_, _, bottom)| bottom)
        .max_by(f64::total_cmp)
        .unwrap();
    let body_rules: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule {
                x1,
                y1,
                x2,
                y2,
                w: 0.5,
                ..
            } if y1 == y2 && *y1 > header_bottom && *x1 > 20.0 => Some((*x1, *x2)),
            _ => None,
        })
        .collect();
    assert_eq!(body_rules, vec![(second, 320.0)]);
    assert_eq!(verticals.iter().filter(|&&(x, _, _)| x == first).count(), 1);
    assert!(poster.warnings.is_empty());
}

#[test]
fn svg_tall_merged_content_uses_combined_row_height_without_duplicate_text() {
    let table = lowered(
        "<table><tr><th>LEFT</th><th>RIGHT</th></tr>\
         <tr><td rowspan=3><a href='https://example.com/tall'><strong>ONE<br>TWO<br>THREE<br>FOUR<br>FIVE<br>SIX</strong></a></td><td>A</td></tr>\
         <tr><td>B</td></tr><tr><td>C</td></tr></table>\n",
    );
    let mut poster = Poster::new(&SvgOptions::default());
    poster.table(&table, 20.0, 220.0);
    assert_eq!(painted_text(&poster), "LEFTRIGHTONETWOTHREEFOURFIVESIXABC");
    let boundary = poster
        .ops
        .iter()
        .find_map(|op| match op {
            Op::Rule { x1, x2, .. } if x1 == x2 => Some(*x1),
            _ => None,
        })
        .unwrap();
    let interior: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule {
                x1,
                y1,
                x2,
                y2,
                w: 0.5,
                ..
            } if y1 == y2 && *x1 == boundary && *x2 == 220.0 => Some(*y1),
            _ => None,
        })
        .collect();
    assert_eq!(interior.len(), 2);
    let bottom = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule {
                y1, y2, w: 0.75, ..
            } if y1 == y2 => Some(*y1),
            _ => None,
        })
        .max_by(f64::total_cmp)
        .unwrap();
    let glyphs: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Glyph {
                y,
                ink: Ink::Accent,
                ..
            } => Some(*y),
            _ => None,
        })
        .collect();
    assert!(glyphs.iter().all(|&y| y < bottom));
    assert!(glyphs.iter().any(|&y| y > interior[1]));
    assert!(poster.warnings.is_empty());
}

#[test]
fn svg_header_rowspan_retains_its_fill_and_leaves_lower_rows_uncovered() {
    let table = lowered(
        "<table><tr><th rowspan=2>HEADER</th><th>A</th></tr>\
         <tr><td>B</td></tr><tr><td>C</td><td>D</td></tr></table>\n",
    );
    let mut poster = Poster::new(&SvgOptions::default());
    poster.table(&table, 20.0, 220.0);
    let fills: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rect {
                x,
                y,
                w,
                h,
                fill: Ink::BgSubtle,
                ..
            } => Some((*x, *y, *w, *h)),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), 2);
    assert_eq!(fills[0].1, fills[1].1);
    assert!(fills[1].2 < fills[0].2);
    assert!(fills[1].3 > fills[0].3);
    assert_eq!(painted_text(&poster), "HEADERABCD");
    assert!(!poster.ops.iter().any(|op| matches!(op,
        Op::Rule { x1, x2, y1, y2, .. }
            if y1 == y2 && *y1 == fills[0].1 + fills[0].3
                && *x1 < fills[1].0 + fills[1].2 && *x2 > fills[1].0
    )));
}

#[test]
fn svg_invalid_vertical_metadata_keeps_visible_source_cells_rectangular() {
    let mut table = Table {
        head: vec![vec![Inline::Text("A".into())]],
        rows: vec![vec![vec![Inline::Text("VISIBLE".into())]]],
        row_spans: vec![TableRowSpan {
            row: 0,
            column: 0,
            span: 2,
        }],
        ..Table::default()
    };
    let mut rejected = Poster::new(&SvgOptions::default());
    rejected.table(&table, 20.0, 220.0);
    table.row_spans.clear();
    let mut rectangular = Poster::new(&SvgOptions::default());
    rectangular.table(&table, 20.0, 220.0);
    assert_eq!(rejected.ops, rectangular.ops);
    assert_eq!(painted_text(&rejected), "AVISIBLE");
}
