//! Actual-source row-span layout through public Flow and browser APIs.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::dep_invalidation::BrowserFlowSession;
use franken_markdown::display::{
    AccessibleReadingNode, AccessibleReadingRole, DisplayItem, DisplayList, DisplayQueryMode,
    DisplayRect, VectorShapeType,
};
use franken_markdown::flow_display::{AssetResult, FlowLayoutOptions, ResumableFlowDisplay};

const MIXED: &str = "<table><tr><th>A</th><th>B</th><th>C</th></tr>\
    <tr><td rowspan=2 colspan=2><a href='https://example.com/merged'><strong>Merged</strong></a></td><td>Upper</td></tr>\
    <tr><td>Lower</td></tr></table>\n";

fn engine(source: &str, batch: usize) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(source, batch);
    engine.process_all().unwrap();
    engine
}

fn shaped(engine: &ResumableFlowDisplay, width: f32) -> DisplayList {
    let fonts =
        franken_markdown::fonts::BundledFlowFonts::new(franken_markdown::theme::FontFamily::Sans)
            .unwrap();
    fonts
        .render(
            engine,
            FlowLayoutOptions {
                viewport_width: width,
                ..FlowLayoutOptions::default()
            },
        )
        .unwrap()
}

fn rows(list: &DisplayList) -> Vec<&AccessibleReadingNode> {
    list.reading_order()
        .iter()
        .filter(|row| {
            matches!(
                row.role,
                AccessibleReadingRole::TableHeaderRow | AccessibleReadingRole::TableRow
            )
        })
        .collect()
}

fn assert_mixed_geometry(list: &DisplayList) {
    let rows = rows(list);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].children.len(), 3);
    assert_eq!(rows[1].children.len(), 2);
    assert_eq!(rows[2].children.len(), 1);
    assert_eq!(rows[1].text, "Merged | Upper");
    assert_eq!(rows[2].text, "Lower");
    let owner = rows[1].children[0].bounds;
    let upper = rows[1].children[1].bounds;
    let lower = rows[2].children[0].bounds;
    assert_eq!(owner.x, rows[0].children[0].bounds.x);
    assert!((owner.right() - rows[0].children[1].bounds.right()).abs() < 0.001);
    assert_eq!(owner.y, upper.y);
    assert!((owner.height - upper.height - lower.height).abs() < 0.001);
    assert!((owner.bottom() - lower.bottom()).abs() < 0.001);
    assert_eq!(upper.x, lower.x);
    assert!(
        rows.iter()
            .flat_map(|row| &row.children)
            .all(|cell| !cell.text.is_empty())
    );
    let borders: Vec<_> = list
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Vector(vector) if vector.shape == VectorShapeType::TableBorder => {
                Some(vector.bounds)
            }
            _ => None,
        })
        .collect();
    assert!(borders.contains(&owner));
    assert!(!borders.iter().any(|border| {
        border.x < owner.right()
            && border.right() > owner.x
            && ((border.bottom() - lower.y).abs() < 0.001 || (border.y - lower.y).abs() < 0.001)
    }));
    let viewport = DisplayRect::new(owner.x, lower.y, owner.width, lower.height);
    let page = list
        .viewport_page(viewport, 0, 100, DisplayQueryMode::Visible)
        .unwrap();
    assert!(page.items.iter().any(|entry| entry.item.bounds() == owner));
}

#[test]
fn vertical_owners_keep_columns_borders_reading_and_viewport_geometry() {
    let engine = engine(MIXED, 1);
    assert_mixed_geometry(&engine.to_display_list());
    let list = shaped(&engine, 240.0);
    assert_mixed_geometry(&list);
    let owner = rows(&list)[1].children[0].bounds;
    let links: Vec<_> = list
        .anchors()
        .filter(|anchor| anchor.anchor_id == "https://example.com/merged")
        .collect();
    assert!(!links.is_empty());
    assert!(links.iter().all(|link| link.bounds.x >= owner.x
        && link.bounds.right() <= owner.right()
        && link.bounds.y >= owner.y
        && link.bounds.bottom() <= owner.bottom()));
}

#[test]
fn pending_rows_determine_vertical_header_geometry_before_the_first_batch() {
    let source = "<table><tr><th rowspan=2>Heading</th><th>Upper</th></tr>\
        <tr><td>one<br>two<br>three<br>four<br>five</td></tr></table>\n";
    let mut partial = ResumableFlowDisplay::new(source, 1);
    while partial.blocks().is_empty() {
        partial.step().unwrap();
    }
    assert_eq!(partial.blocks().len(), 1);
    let before = shaped(&partial, 200.0);
    let estimated = partial.to_display_list();
    partial.process_all().unwrap();
    let complete = shaped(&partial, 200.0);
    assert_eq!(before.reading_order()[0], complete.reading_order()[0]);
    assert_eq!(
        estimated.reading_order()[0],
        partial.to_display_list().reading_order()[0]
    );
    assert_eq!(complete, shaped(&engine(source, 200), 200.0));
    let rows = rows(&complete);
    assert!(rows[0].children[0].bounds.height > rows[0].children[1].bounds.height);
    assert_eq!(rows[1].children.len(), 1);
    assert!(
        (rows[0].children[0].bounds.bottom() - rows[1].children[0].bounds.bottom()).abs() < 0.001
    );
}

#[test]
fn long_styled_owner_gets_combined_height_and_keeps_each_line_inside_its_cell() {
    let source = "<table><tr><th>Left</th><th>Right</th></tr>\
        <tr><td rowspan=3><a href='https://example.com/tall'><b>One<br>Two<br>Three<br>Four<br>Five<br>Six</b></a></td><td>A</td></tr>\
        <tr><td>B</td></tr><tr><td>C</td></tr></table>\n";
    let list = shaped(&engine(source, 1), 180.0);
    let rows = rows(&list);
    let owner = rows[1].children[0].bounds;
    assert_eq!(rows[2].children.len(), 1);
    assert_eq!(rows[3].children.len(), 1);
    assert!((owner.bottom() - rows[3].children[0].bounds.bottom()).abs() < 0.001);
    let links: Vec<_> = list
        .anchors()
        .filter(|anchor| anchor.anchor_id == "https://example.com/tall")
        .collect();
    assert!(links.len() >= 6);
    assert!(
        links
            .iter()
            .all(|anchor| anchor.bounds.y >= owner.y && anchor.bounds.bottom() <= owner.bottom())
    );
    assert!(
        links
            .iter()
            .any(|anchor| anchor.bounds.y > rows[3].children[0].bounds.y)
    );
    assert_eq!(
        rows.iter()
            .flat_map(|row| &row.children)
            .filter(|cell| cell.text.contains("One"))
            .count(),
        1
    );
}

#[test]
fn resolved_inline_image_resizes_only_its_real_multirow_owner() {
    let source = "<table><tr><th>Image</th><th>Value</th></tr>\
        <tr><td rowspan=2>Before<br><img src='local.png' alt='Local image'><br>After</td><td>A</td></tr>\
        <tr><td>B</td></tr></table>\n";
    let mut short_heights = [0.0; 2];
    for natural_height in [8, 170] {
        let mut engine = engine(source, 20);
        let request = engine.unresolved_assets()[0].clone();
        engine
            .provide_asset(AssetResult {
                request_id: request.id,
                generation: request.generation,
                width: 50,
                height: natural_height,
                bytes: None,
            })
            .unwrap();
        for (index, list) in [engine.to_display_list(), shaped(&engine, 200.0)]
            .into_iter()
            .enumerate()
        {
            let rows = rows(&list);
            assert_eq!(rows[1].children.len(), 2);
            assert_eq!(rows[2].children.len(), 1);
            let owner = rows[1].children[0].bounds;
            let upper = rows[1].children[1].bounds;
            let lower = rows[2].children[0].bounds;
            assert!((owner.height - upper.height - lower.height).abs() < 0.001);
            assert!((owner.bottom() - lower.bottom()).abs() < 0.001);
            let images: Vec<_> = list
                .items()
                .iter()
                .filter_map(|item| match item {
                    DisplayItem::Image(image) => Some(image),
                    _ => None,
                })
                .collect();
            assert_eq!(images.len(), 1);
            let image = images[0];
            assert_eq!(image.request_id, request.id.0);
            assert!(image.is_resolved);
            // Table images use the documented inline cap, not full-size figure
            // sizing. Authored breaks make the capped height affect this span.
            let expected_height =
                (natural_height as f32).min(1.75 * FlowLayoutOptions::default().body_size);
            assert!((image.bounds.height - expected_height).abs() < 0.001);
            assert!(
                (image.bounds.width / image.bounds.height - 50.0 / natural_height as f32).abs()
                    < 0.001
            );
            assert!(image.bounds.x >= owner.x && image.bounds.right() <= owner.right());
            assert!(image.bounds.y >= owner.y && image.bounds.bottom() <= owner.bottom());
            assert_eq!(
                rows.iter()
                    .flat_map(|row| &row.children)
                    .filter(|cell| cell.text.contains("Local image"))
                    .count(),
                1
            );
            if natural_height == 8 {
                short_heights[index] = owner.height;
            } else {
                assert!(owner.height > short_heights[index]);
            }
        }
    }
}

#[test]
fn completely_covered_rows_have_no_phantom_cells_but_keep_source_and_height() {
    let source = "<table><tr><th>H1</th><th>H2</th></tr>\
        <tr><td rowspan=3 colspan=2>Whole</td></tr><tr></tr><tr></tr></table>\n";
    let engine = engine(source, 1);
    let list = shaped(&engine, 120.0);
    let rows = rows(&list);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].children.len(), 1);
    assert!(rows[2].children.is_empty() && rows[3].children.is_empty());
    assert!(rows[2].text.is_empty() && rows[3].text.is_empty());
    assert!(rows[1].children[0].bounds.height >= 3.0 * 28.0);
    assert_eq!(
        engine.source_span_for_block(1),
        engine.source_span_for_block(3)
    );
}

#[test]
fn vertical_table_reading_pages_keep_owner_extents_and_lower_row_link_columns() {
    let source = concat!(
        "# Before\n\n<table><tr><th>A</th><th>B</th><th>C</th></tr>",
        "<tr><td rowspan=2 colspan=2>Owner</td><td>Upper</td></tr>",
        "<tr><td><a href='#before'><strong>Lower</strong></a></td></tr></table>",
    );
    let state = BrowserFlowSession::new(source, "sans", FlowLayoutOptions::default()).unwrap();
    let first = state
        .reading_json(state.revision(), state.layout_revision(), 2, 1)
        .unwrap();
    assert_eq!(first.matches("\"role\":\"table-cell\"").count(), 2);
    assert!(first.contains("\"columnSpan\":2,\"rowSpan\":2"));
    let lower = state
        .reading_json(state.revision(), state.layout_revision(), 3, 1)
        .unwrap();
    assert_eq!(lower.matches("\"role\":\"table-cell\"").count(), 1);
    assert!(!lower.contains("\"rowSpan\""));
    assert!(!lower.contains("\"columnSpan\""));
    assert!(lower.contains("\"text\":\"Lower\""));
    assert!(lower.contains("\"activeTarget\":\"#before\""));
    assert!(lower.contains("\"bold\":true"));
}
