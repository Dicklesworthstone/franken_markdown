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
        row_spans: Vec::new(),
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

fn panel_options() -> SvgOptions {
    let mut options = SvgOptions::default();
    options.theme.spacing.table_cell_padding_x_em = 0.5;
    options
}

fn numbered_table(columns: usize) -> Table {
    Table {
        align: vec![Align::Left; columns],
        head: (0..columns)
            .map(|column| text(&format!("H{column:02}")))
            .collect(),
        rows: vec![
            (0..columns)
                .map(|column| text(&format!("B{column:02}")))
                .collect(),
        ],
        row_spans: Vec::new(),
        col_spans: Vec::new(),
    }
}

fn merge(table: &mut Table, row: usize, column: usize, span: usize, content: Vec<Inline>) {
    let cells = if row == 0 {
        &mut table.head
    } else {
        &mut table.rows[row - 1]
    };
    cells[column] = content;
    for covered in &mut cells[column + 1..column + span] {
        covered.clear();
    }
    table.col_spans.push(TableColumnSpan { row, column, span });
    table
        .col_spans
        .sort_unstable_by_key(|span| (span.row, span.column));
}

fn linked(label: &str, destination: &str) -> Vec<Inline> {
    vec![Inline::Link {
        dest: destination.to_owned(),
        title: None,
        content: vec![Inline::Strong(text(label))],
    }]
}

#[derive(Debug)]
struct Panel {
    top: f64,
    header_bottom: f64,
    bottom: f64,
}

fn panels(poster: &Poster) -> Vec<Panel> {
    poster
        .ops
        .iter()
        .filter_map(|op| {
            let Op::Rect {
                x,
                y,
                w,
                h,
                fill: Ink::BgSubtle,
                ..
            } = op
            else {
                return None;
            };
            let bottom = poster
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Rule {
                        x1,
                        y1,
                        x2,
                        y2,
                        w: 0.75,
                        ..
                    } if *x1 == *x && *x2 == *x + *w && y1 == y2 && *y1 > *y => Some(*y1),
                    _ => None,
                })
                .min_by(f64::total_cmp)
                .unwrap();
            Some(Panel {
                top: *y,
                header_bottom: y + h,
                bottom,
            })
        })
        .collect()
}

fn column_boundaries(poster: &Poster, panel: &Panel) -> Vec<f64> {
    let mut boundaries: Vec<_> = poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule { x1, y1, x2, y2, .. }
                if x1 == x2 && *y1 >= panel.top && *y2 <= panel.bottom =>
            {
                Some(*x1)
            }
            _ => None,
        })
        .collect();
    boundaries.sort_by(f64::total_cmp);
    boundaries.dedup();
    boundaries
}

fn body_bottom(poster: &Poster, panel: &Panel) -> f64 {
    poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Rule { y1, y2, w: 0.5, .. }
                if y1 == y2 && *y1 > panel.header_bottom && *y1 <= panel.bottom =>
            {
                Some(*y1)
            }
            _ => None,
        })
        .min_by(f64::total_cmp)
        .unwrap()
}

fn has_vertical(poster: &Poster, x: f64, top: f64, bottom: f64) -> bool {
    poster.ops.iter().any(|op| {
        matches!(op,
            Op::Rule { x1, x2, y1, y2, .. }
                if *x1 == x && *x2 == x && *y1 < bottom && *y2 > top
        )
    })
}

fn linked_glyphs(poster: &Poster, panel: &Panel) -> Vec<(f64, f64, f64)> {
    // These fixtures contain only plain text and strong links. Flattening
    // assigns Accent to link runs; ordinary table cells retain Fg, so the
    // body bounds and actual painted ink select only the linked glyphs.
    poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Glyph {
                slot,
                gid,
                x,
                y,
                size,
                ink: Ink::Accent,
            } if *y > panel.header_bottom && *y < panel.bottom => {
                let font = poster.font_for_slot(*slot).unwrap();
                let advance =
                    f64::from(font.advance_width(*gid)) * size / f64::from(font.units_per_em);
                Some((*x, *y, x + advance))
            }
            _ => None,
        })
        .collect()
}

fn painted_text(poster: &Poster) -> String {
    poster
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Glyph { slot, gid, .. } => {
                let font = poster.font_for_slot(*slot).unwrap();
                Some(
                    ('!'..='~')
                        .find(|ch| font.glyph_index(*ch) == *gid)
                        .unwrap(),
                )
            }
            _ => None,
        })
        .collect()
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
fn a_crossing_svg_header_repeats_its_label_and_link_in_each_panel() {
    let mut table = numbered_table(13);
    // Seven columns fit: the first panel ends at source column six, and
    // the second repeats zero before source columns seven through twelve.
    merge(
        &mut table,
        0,
        6,
        2,
        linked("Cut", "https://example.com/group"),
    );
    let options = panel_options();
    let mut poster = Poster::new(&options);
    poster.table(&table, 20.0, 230.0);
    assert_eq!(
        poster
            .warnings
            .iter()
            .filter(|warning| warning.code == "svg_table_span_fallback")
            .count(),
        1
    );
    assert_eq!(panels(&poster).len(), 2);
    let painted = painted_text(&poster);
    assert_eq!(painted.matches("Cut").count(), 2);
    for column in 0..13 {
        assert_eq!(
            painted.matches(&format!("B{column:02}")).count(),
            if column == 0 { 2 } else { 1 }
        );
    }
    let height = poster.y + 20.0;
    let output = poster.emit(height);
    let svg = std::str::from_utf8(&output.0).unwrap();
    assert_eq!(svg.matches("href=\"https://example.com/group\"").count(), 2);
}

#[test]
fn complete_svg_panel_spans_keep_combined_ink_borders_alignment_and_links() {
    let first_label = "ooooooo";
    let second_label = "zzzzzzzzzzzz";
    let mut table = numbered_table(13);
    table.head[0] = text("ID");
    table.align[8] = Align::Right;
    merge(&mut table, 0, 1, 2, text("GroupOne"));
    merge(&mut table, 0, 8, 3, text("GroupTwo"));
    merge(
        &mut table,
        1,
        1,
        2,
        linked(first_label, "https://example.com/first"),
    );
    merge(
        &mut table,
        1,
        8,
        3,
        linked(second_label, "https://example.com/second"),
    );
    table.rows.push(
        (0..13)
            .map(|column| text(&format!("C{column:02}")))
            .collect(),
    );
    let options = panel_options();
    let mut poster = Poster::new(&options);
    poster.table(&table, 20.0, 230.0);
    assert!(poster.warnings.is_empty(), "{:?}", poster.warnings);
    let panels = panels(&poster);
    assert_eq!(panels.len(), 2);
    for (panel, origin, span, count) in [(&panels[0], 1, 2, 7), (&panels[1], 2, 3, 12)] {
        let boundaries = column_boundaries(&poster, panel);
        assert_eq!(boundaries.len(), 6);
        let left = boundaries[origin - 1];
        let right = boundaries[origin + span - 1];
        let bottom = body_bottom(&poster, panel);
        for &inside in &boundaries[origin..origin + span - 1] {
            assert!(!has_vertical(&poster, inside, panel.top, bottom));
            assert!(has_vertical(&poster, inside, bottom, panel.bottom));
        }
        let glyphs = linked_glyphs(&poster, panel);
        assert_eq!(glyphs.len(), count);
        assert!(glyphs.iter().all(|&(_, y, _)| y == glyphs[0].1));
        assert!(
            glyphs
                .iter()
                .all(|&(x, _, end)| x >= left + poster.table_pad_x - 1e-7
                    && end <= right - poster.table_pad_x + 1e-7)
        );
        assert!(glyphs[0].0 < boundaries[origin]);
        assert!(glyphs.last().unwrap().2 > boundaries[origin]);
    }
    let second = linked_glyphs(&poster, &panels[1]);
    let second_right = column_boundaries(&poster, &panels[1])[4];
    assert!((second.last().unwrap().2 - (second_right - poster.table_pad_x)).abs() < 1e-7);
    let painted = painted_text(&poster);
    assert_eq!(painted.matches("ID").count(), 2);
    for column in 0..13 {
        assert_eq!(
            painted.matches(&format!("C{column:02}")).count(),
            if column == 0 { 2 } else { 1 }
        );
    }
    let height = poster.y + 20.0;
    let output = poster.emit(height);
    let svg = std::str::from_utf8(&output.0).unwrap();
    for (target, label) in [("first", first_label), ("second", second_label)] {
        assert_eq!(
            svg.matches(&format!("href=\"https://example.com/{target}\""))
                .count(),
            1
        );
        assert_eq!(svg.matches(&format!("aria-label=\"{label}\"")).count(), 1);
    }
    let mut again = Poster::new(&options);
    again.table(&table, 20.0, 230.0);
    assert_eq!(output, again.emit(height));
}

#[test]
fn repeated_svg_context_keeps_its_full_span_only_where_covered_columns_are_present() {
    let mut table = numbered_table(13);
    merge(
        &mut table,
        1,
        0,
        2,
        linked("ooooooo", "https://example.com/context"),
    );
    let mut poster = Poster::new(&panel_options());
    poster.table(&table, 20.0, 230.0);
    let panels = panels(&poster);
    assert_eq!(panels.len(), 2);
    let first_boundary = column_boundaries(&poster, &panels[0])[0];
    assert!(!has_vertical(
        &poster,
        first_boundary,
        panels[0].header_bottom,
        panels[0].bottom
    ));
    let second_boundary = column_boundaries(&poster, &panels[1])[0];
    assert!(has_vertical(
        &poster,
        second_boundary,
        panels[1].header_bottom,
        panels[1].bottom
    ));
    let first = linked_glyphs(&poster, &panels[0]);
    let second = linked_glyphs(&poster, &panels[1]);
    assert_eq!(first.len(), 7);
    assert_eq!(second.len(), 7);
    assert!(first.iter().all(|&(_, y, _)| y == first[0].1));
    assert!(second.iter().any(|&(_, y, _)| y != second[0].1));
    assert!(
        second
            .iter()
            .all(|&(_, _, end)| end <= second_boundary - poster.table_pad_x + 1e-7)
    );
    let mut second_lines: Vec<_> = second.iter().map(|&(_, y, _)| y).collect();
    second_lines.sort_by(f64::total_cmp);
    second_lines.dedup();
    let regions = 1 + second_lines.len();
    assert_eq!(
        poster
            .warnings
            .iter()
            .filter(|warning| warning.code == "svg_table_span_fallback")
            .count(),
        1
    );
    let height = poster.y + 20.0;
    let output = poster.emit(height);
    let svg = std::str::from_utf8(&output.0).unwrap();
    assert_eq!(
        svg.matches("href=\"https://example.com/context\"").count(),
        regions
    );
    assert_eq!(svg.matches("aria-label=\"ooooooo\"").count(), regions);
}

#[test]
fn crossing_svg_spans_leave_complete_spans_in_other_panels_merged() {
    let mut table = numbered_table(19);
    merge(&mut table, 0, 1, 2, text("OK"));
    merge(&mut table, 0, 12, 2, text("CUT"));
    let mut poster = Poster::new(&panel_options());
    poster.table(&table, 20.0, 230.0);
    let panels = panels(&poster);
    assert_eq!(panels.len(), 3);
    let first_boundary = column_boundaries(&poster, &panels[0])[1];
    assert!(!has_vertical(
        &poster,
        first_boundary,
        panels[0].top,
        panels[0].header_bottom
    ));
    for panel in &panels[1..] {
        for boundary in column_boundaries(&poster, panel) {
            assert!(has_vertical(
                &poster,
                boundary,
                panel.top,
                panel.header_bottom
            ));
        }
    }
    let painted = painted_text(&poster);
    assert_eq!(painted.matches("CUT").count(), 2);
    for column in 0..19 {
        assert_eq!(
            painted.matches(&format!("B{column:02}")).count(),
            if column == 0 { 3 } else { 1 }
        );
    }
    assert_eq!(
        poster
            .warnings
            .iter()
            .filter(|warning| warning.code == "svg_table_span_fallback")
            .count(),
        1
    );
}
