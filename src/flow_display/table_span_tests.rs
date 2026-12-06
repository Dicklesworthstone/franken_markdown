//! Cross-layer span behavior exercised through actual HTML normalization and fonts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::display::{AccessibleReadingRole, DisplayItem, DisplayList};
use crate::flow_display::{
    DisplayBlock, FlowDisplayLimits, FlowLayoutError, FlowLayoutOptions, ResumableFlowDisplay,
};

const SOURCE: &str = "<table><tr><th colspan=\"2\">Combined heading</th><th>ID</th></tr><tr><td>A</td><td>B</td><td>C</td></tr><tr><td>Code</td><td colspan=\"2\"><a href=\"https://example.com/merged\"><strong>Merged body</strong></a></td></tr></table>\n";

fn engine(batch: usize) -> ResumableFlowDisplay {
    source_engine(SOURCE, batch)
}

fn source_engine(source: &str, batch: usize) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(source, batch);
    engine.process_all().unwrap();
    engine
}

fn render(engine: &ResumableFlowDisplay) -> DisplayList {
    render_width(engine, 240.0).unwrap()
}

fn render_width(engine: &ResumableFlowDisplay, width: f32) -> Result<DisplayList, FlowLayoutError> {
    let fonts = crate::fonts::BundledFlowFonts::new(crate::theme::FontFamily::Sans).unwrap();
    fonts.render(
        engine,
        FlowLayoutOptions {
            viewport_width: width,
            ..FlowLayoutOptions::default()
        },
    )
}

fn assert_origins(list: &DisplayList) {
    let rows: Vec<_> = list
        .reading_order()
        .iter()
        .filter(|row| {
            matches!(
                row.role,
                AccessibleReadingRole::TableRow | AccessibleReadingRole::TableHeaderRow
            )
        })
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].children.len(), 2);
    assert_eq!(rows[1].children.len(), 3);
    assert_eq!(rows[2].children.len(), 2);
    assert_eq!(rows[0].text, "Combined heading | ID");
    assert_eq!(rows[2].text, "Code | Merged body");
    let merged_header = &rows[0].children[0].bounds;
    let first = &rows[1].children[0].bounds;
    let second = &rows[1].children[1].bounds;
    assert!((merged_header.width - first.width - second.width).abs() < 0.001);
    assert_eq!(merged_header.x, first.x);
    assert!((merged_header.right() - second.right()).abs() < 0.001);
    let merged_body = &rows[2].children[1].bounds;
    let third = &rows[1].children[2].bounds;
    assert_eq!(merged_body.x, second.x);
    assert!((merged_body.right() - third.right()).abs() < 0.001);
    for cell in rows.iter().flat_map(|row| &row.children) {
        assert!(
            !cell.text.is_empty(),
            "covered source slots are not accessibility cells"
        );
    }
}

#[test]
fn flow_spans_share_real_width_and_accessibility_origins_in_shaped_and_estimated_layouts() {
    let engine = engine(1);
    assert_origins(&engine.to_display_list());
    let list = render(&engine);
    assert_origins(&list);
    let link = list
        .anchors()
        .find(|anchor| anchor.anchor_id == "https://example.com/merged")
        .unwrap();
    assert!(link.bounds.width > 0.0);
    let linked = list
        .reading_order()
        .iter()
        .find(|row| row.text == "Code | Merged body")
        .unwrap();
    let cell = &linked.children[1].bounds;
    assert!(link.bounds.x >= cell.x && link.bounds.right() <= cell.right());
    assert!(
        list.items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Text(text) => Some(text),
                _ => None,
            })
            .all(|text| text.bounds.right() <= 240.001)
    );
}

#[test]
fn span_geometry_and_source_ownership_are_independent_of_emission_batch_size() {
    let first = engine(1);
    let second = engine(100);
    assert_eq!(render(&first), render(&second));
    for index in 0..first.blocks().len() {
        assert_eq!(
            first.source_span_for_block(index),
            second.source_span_for_block(index)
        );
    }
}

#[test]
fn span_metadata_is_admitted_before_allocating_or_publishing_a_row() {
    let spans = [TableColumnSpan {
        row: 0,
        column: 0,
        span: 2,
    }];
    assert!(row_map(&spans, 0, usize::MAX, usize::MAX).is_err());
    assert!(row_map(&spans, 0, 2, std::mem::size_of::<usize>()).is_err());
    assert_eq!(row_map(&spans, 1, 2, 0).unwrap(), Vec::<usize>::new());
    let mut engine = ResumableFlowDisplay::try_with_limits(
        SOURCE,
        100,
        1,
        FlowDisplayLimits {
            max_output_bytes: 16,
            ..FlowDisplayLimits::default()
        },
    )
    .unwrap();
    assert!(engine.process_all().is_err());
    assert!(
        engine.blocks().is_empty(),
        "refused projection publishes no partial table"
    );
}

#[test]
fn merged_only_columns_fit_the_visible_cell_without_losing_source_or_links() {
    let source = "<table><tr><th colspan=1000>Heading</th></tr><tr><td colspan=1000><a href=\"https://example.com/wide\">Merged linked words</a></td></tr></table>\n";
    let mut stepped = ResumableFlowDisplay::new(source, 1);
    while stepped.blocks().is_empty() {
        stepped.step().unwrap();
    }
    assert_eq!(stepped.blocks().len(), 1);
    let partial = render_width(&stepped, 96.0).unwrap();
    stepped.process_all().unwrap();
    let list = render_width(&stepped, 96.0).unwrap();
    assert_eq!(partial.reading_order()[0], list.reading_order()[0]);
    assert_eq!(
        list,
        render_width(&source_engine(source, 100), 96.0).unwrap()
    );
    let DisplayBlock::TableHeader { cells } = &stepped.blocks()[0] else {
        panic!("expected the original header grid");
    };
    assert_eq!(cells.len(), 1000);
    let source_span = stepped.source_span_for_block(0).unwrap();
    assert!(!source_span.is_empty());
    assert_eq!(stepped.source_span_for_block(1), Some(source_span));
    assert_eq!(list.reading_order().len(), 2);
    for row in list.reading_order() {
        assert_eq!(row.children.len(), 1);
        assert_eq!(row.children[0].bounds.x, 0.0);
        assert_eq!(row.children[0].bounds.width, 96.0);
        assert_eq!(row.children[0].source_span, source_span);
    }
    let links: Vec<_> = list
        .anchors()
        .filter(|anchor| anchor.anchor_id == "https://example.com/wide")
        .collect();
    assert!(!links.is_empty());
    let cell = list.reading_order()[1].children[0].bounds;
    assert!(links.iter().all(|link| {
        link.bounds.width > 0.0 && link.bounds.x >= cell.x && link.bounds.right() <= cell.right()
    }));
    assert!(list.items().iter().all(|item| match item {
        DisplayItem::Text(text) => text.bounds.right() <= 96.001,
        _ => true,
    }));
}

#[test]
fn staggered_merged_groups_match_the_equivalent_visible_column_grid() {
    let source = |all, left, right, quarter, rest| {
        format!(
            "<table><tr><th colspan={all}>Group heading</th></tr>\
             <tr><td colspan={left}>Left</td><td colspan={right}>Right</td></tr>\
             <tr><td colspan={quarter}>Quarter</td><td colspan={rest}>Remaining words</td></tr></table>\n"
        )
    };
    let wide = render_width(&source_engine(&source(1000, 500, 500, 250, 750), 1), 160.0).unwrap();
    let compact = render_width(&source_engine(&source(3, 2, 1, 1, 2), 100), 160.0).unwrap();
    let cells = |list: &DisplayList| {
        list.reading_order()
            .iter()
            .map(|row| {
                row.children
                    .iter()
                    .map(|cell| (cell.text.clone(), cell.bounds))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let paint = |list: &DisplayList| {
        list.items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Text(text) => Some((text.text.clone(), text.bounds)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(cells(&wide), cells(&compact));
    assert_eq!(paint(&wide), paint(&compact));
}

#[test]
fn ordinary_rows_keep_their_column_minima_even_before_they_are_published() {
    let ordinary = "<td>x</td>".repeat(20);
    for source in [
        format!("<table><tr><th colspan=20>Heading</th></tr><tr>{ordinary}</tr></table>\n"),
        format!("<table><tr>{ordinary}</tr><tr><td colspan=20>Body</td></tr></table>\n"),
    ] {
        let mut engine = ResumableFlowDisplay::new(&source, 1);
        while engine.blocks().is_empty() {
            engine.step().unwrap();
        }
        assert_eq!(engine.blocks().len(), 1);
        let partial = render_width(&engine, 120.0).unwrap_err();
        assert!(matches!(partial, FlowLayoutError::TableTooNarrow { .. }));
        engine.process_all().unwrap();
        assert_eq!(render_width(&engine, 120.0).unwrap_err(), partial);
    }
}

#[test]
fn collapsed_tracks_preserve_real_glyph_minima_and_physical_grid_budgets() {
    let source = |columns| format!("<table><tr><th colspan={columns}>MMMM</th></tr></table>\n");
    let wide = source_engine(&source(1000), 1);
    let ordinary = source_engine(&source(1), 1);
    let rejected = render_width(&wide, 12.0).unwrap_err();
    assert!(matches!(rejected, FlowLayoutError::TableTooNarrow { .. }));
    assert_eq!(rejected, render_width(&ordinary, 12.0).unwrap_err());
    let fonts = crate::fonts::BundledFlowFonts::new(crate::theme::FontFamily::Sans).unwrap();
    assert_eq!(
        fonts
            .render(
                &wide,
                FlowLayoutOptions {
                    viewport_width: 96.0,
                    max_items: 16,
                    ..FlowLayoutOptions::default()
                },
            )
            .unwrap_err(),
        FlowLayoutError::BudgetExceeded("table columns")
    );
}
