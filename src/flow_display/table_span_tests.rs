//! Cross-layer span behavior exercised through actual HTML normalization and fonts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::display::{AccessibleReadingRole, DisplayItem, DisplayList};
use crate::flow_display::{FlowDisplayLimits, FlowLayoutOptions, ResumableFlowDisplay};

const SOURCE: &str = "<table><tr><th colspan=\"2\">Combined heading</th><th>ID</th></tr><tr><td>A</td><td>B</td><td>C</td></tr><tr><td>Code</td><td colspan=\"2\"><a href=\"https://example.com/merged\"><strong>Merged body</strong></a></td></tr></table>\n";

fn engine(batch: usize) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(SOURCE, batch);
    engine.process_all().unwrap();
    engine
}

fn render(engine: &ResumableFlowDisplay) -> DisplayList {
    let fonts = crate::fonts::BundledFlowFonts::new(crate::theme::FontFamily::Sans).unwrap();
    fonts
        .render(
            engine,
            FlowLayoutOptions {
                viewport_width: 240.0,
                ..FlowLayoutOptions::default()
            },
        )
        .unwrap()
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
