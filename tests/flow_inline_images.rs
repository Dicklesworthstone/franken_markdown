//! Public measured-Flow image placement, reading text, and asset ownership.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::display::{
    AccessibleReadingNode, AccessibleReadingRole, DisplayImage, DisplayItem, DisplayList,
};
use franken_markdown::flow_display::{
    AssetResult, FlowDisplayError, FlowDisplayLimits, FlowInlineStyle, FlowLayoutError,
    FlowLayoutOptions, FlowTextRole, ResumableFlowDisplay,
};
use franken_markdown::text::{
    Direction, FontId, FontOrigin, OwnedTextRun, RunGlyph, TextCluster, TextRunContext,
    TextRunMetrics,
};
use std::collections::BTreeSet;

// Deterministic controlled metrics, not an external font oracle.
fn measured(text: &str, size: f32, _role: FlowTextRole) -> Result<OwnedTextRun, String> {
    let context = TextRunContext {
        font_id: FontId::new(1),
        font_size: size,
        script: *b"latn",
        language: *b"dflt",
        direction: Direction::LeftToRight,
        font_origin: FontOrigin::BundledFace,
    };
    let mut run = OwnedTextRun {
        vertical_metrics: None,
        context,
        logical_text: text.to_owned(),
        clusters: Vec::new(),
        glyphs: Vec::new(),
        total_advance: 0.0,
    };
    let mut chars = text.char_indices().peekable();
    let mut utf16 = 0;
    while let Some((start, ch)) = chars.next() {
        let mut end = start + ch.len_utf8();
        if ch == 'f' && chars.peek().is_some_and(|(_, c)| *c == 'i') {
            let (index, c) = chars.next().unwrap();
            end = index + c.len_utf8();
        }
        while chars
            .peek()
            .is_some_and(|(_, c)| ('\u{0300}'..='\u{036f}').contains(c))
        {
            let (index, c) = chars.next().unwrap();
            end = index + c.len_utf8();
        }
        let index = run.clusters.len();
        let units = text[start..end].encode_utf16().count();
        run.clusters.push(TextCluster {
            cluster_index: index,
            byte_range: start..end,
            utf16_range: utf16..utf16 + units,
            glyph_range: index..index + 1,
            x_start: run.total_advance,
            x_end: run.total_advance + 10.0,
            font_id: FontId::new(1),
        });
        run.glyphs.push(RunGlyph {
            glyph_id: 1,
            font_id: FontId::new(1),
            cluster_index: index,
            x_advance: 10.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        });
        utf16 += units;
        run.total_advance += 10.0;
    }
    Ok(run)
}

fn engine(source: &str) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(source, 2);
    engine.process_all().unwrap();
    engine
}

fn shape(
    text: &str,
    size: f32,
    role: FlowTextRole,
    _style: FlowInlineStyle,
) -> Result<OwnedTextRun, String> {
    assert!(
        !text.contains('\u{fffc}'),
        "private image slot reached the host"
    );
    let mut run = measured(text, size, role)?;
    run.vertical_metrics = Some(TextRunMetrics {
        ascent: size * 0.8,
        descent: size * 0.2,
    });
    Ok(run)
}

fn options(width: f32) -> FlowLayoutOptions {
    FlowLayoutOptions {
        viewport_width: width,
        ..FlowLayoutOptions::default()
    }
}

fn resolve(engine: &mut ResumableFlowDisplay, width: u32, height: u32) {
    for request in engine.unresolved_assets().to_vec() {
        engine
            .provide_asset(AssetResult {
                request_id: request.id,
                generation: request.generation,
                width,
                height,
                bytes: None,
            })
            .unwrap();
    }
}

fn images(list: &DisplayList) -> Vec<&DisplayImage> {
    list.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Image(image) => Some(image),
            _ => None,
        })
        .collect()
}

fn assert_no_private_text(list: &DisplayList) {
    fn reading(nodes: &[AccessibleReadingNode]) {
        for node in nodes {
            assert!(!node.text.contains('\u{fffc}'));
            reading(&node.children);
        }
    }
    reading(list.reading_order());
    for item in list.items() {
        if let DisplayItem::Text(text) = item {
            assert!(!text.text.contains('\u{fffc}'));
            let run = text.font_run.as_ref().unwrap();
            assert!(!run.logical_text.contains('\u{fffc}'));
            for cluster in &run.clusters {
                assert!(run.logical_text.get(cluster.byte_range.clone()).is_some());
            }
        }
    }
}

#[test]
fn heading_and_table_images_paint_once_with_links_and_reading_alt() {
    let source = "# Start [![badge](badge.png)](https://example.test/build) finish\n\n\
                  | Flag | Notes |\n|---|---|\n| ![plot](plot.png) | retained |";
    let mut engine = engine(source);
    assert_eq!(engine.unresolved_assets().len(), 2);
    let unresolved = engine
        .to_styled_display_list(options(360.0), shape)
        .unwrap();
    assert!(images(&unresolved).iter().all(|image| !image.is_resolved));
    resolve(&mut engine, 16, 8);
    let list = engine
        .to_styled_display_list(options(360.0), shape)
        .unwrap();
    let painted = images(&list);
    assert_eq!(painted.len(), 2);
    assert!(painted.iter().all(|image| image.is_resolved));
    assert_eq!(painted[0].bounds.width, 16.0);
    assert_eq!(painted[0].bounds.height, 8.0);
    let heading = &list.reading_order()[0];
    assert_eq!(heading.text, "Start badge finish");
    assert!(heading.children.is_empty());
    assert!(
        heading
            .bounds
            .contains_point(painted[0].bounds.x + 1.0, painted[0].bounds.y + 1.0)
    );
    assert!(
        list.anchors()
            .any(|anchor| anchor.is_heading && anchor.anchor_id == "start-badge-finish")
    );
    assert_eq!(
        list.link_at_point(painted[0].bounds.x + 1.0, painted[0].bounds.y + 1.0)
            .unwrap()
            .anchor_id,
        "https://example.test/build"
    );
    let row = list
        .reading_order()
        .iter()
        .find(|node| node.role == AccessibleReadingRole::TableRow)
        .unwrap();
    assert_eq!(row.children.len(), 2);
    assert_eq!(row.children[0].text, "plot");
    assert!(row.children[0].children.is_empty());
    assert!(
        row.children[0]
            .bounds
            .contains_point(painted[1].bounds.x + 1.0, painted[1].bounds.y + 1.0)
    );
    assert!(list.items().iter().all(|item| match item {
        DisplayItem::Text(text) => !text.text.contains("badge") && !text.text.contains("plot"),
        _ => true,
    }));
    assert_no_private_text(&list);
}

#[test]
fn decorative_adjacent_images_keep_distinct_zero_length_occurrences() {
    let source = "# ![](one.png)![](two.png)\n\n\
                  | | |\n|---|---|\n| ![](one.png)![](two.png) | x |";
    let mut engine = engine(source);
    assert_eq!(engine.unresolved_assets().len(), 4);
    let ids: BTreeSet<_> = engine.unresolved_assets().iter().map(|r| r.id.0).collect();
    resolve(&mut engine, 20, 10);
    // The original three-argument shaper has no vertical metrics. Image-only
    // cells/headings still have fully known geometry and no fake text.
    let list = engine
        .to_shaped_display_list(options(160.0), measured)
        .unwrap();
    let painted = images(&list);
    assert_eq!(
        painted
            .iter()
            .map(|image| image.request_id)
            .collect::<BTreeSet<_>>(),
        ids
    );
    assert!(painted.iter().all(|image| image.alt_text.is_empty()));
    assert_eq!(painted[0].bounds.right(), painted[1].bounds.x);
    assert_eq!(painted[2].bounds.right(), painted[3].bounds.x);
    assert_eq!(list.reading_order()[0].text, "");
    assert!(
        list.anchors()
            .any(|anchor| anchor.is_heading && anchor.anchor_id == "section")
    );
    let row = list
        .reading_order()
        .iter()
        .find(|node| node.role == AccessibleReadingRole::TableRow)
        .unwrap();
    assert_eq!(row.children[0].text, "");
    assert!(
        painted
            .iter()
            .all(|image| image.source_span.slice(source).is_some())
    );
    assert_no_private_text(&list);
}

#[test]
fn mixed_paragraph_list_and_quote_images_are_inline_but_figures_stay_full_size() {
    let source = "Before [![status](badge.png)](https://example.test) after.\n\n\
                  - Before ![](badge.png) after.\n\n\
                  > Before ![quote](badge.png) after.\n\n\
                  ![figure](badge.png)\n\n![first](badge.png) ![second](badge.png)";
    let mut engine = engine(source);
    assert_eq!(engine.unresolved_assets().len(), 6);
    resolve(&mut engine, 160, 80);
    let list = engine
        .to_styled_display_list(options(400.0), shape)
        .unwrap();
    let painted = images(&list);
    assert_eq!(painted.len(), 6);
    for image in &painted[..3] {
        assert_eq!(image.bounds.height, 24.5);
        assert_eq!(image.bounds.width, 49.0);
    }
    for image in &painted[3..] {
        assert_eq!(image.bounds.height, 80.0);
        assert_eq!(image.bounds.width, 160.0);
    }
    assert_eq!(list.reading_order()[0].text, "Before status after.");
    assert_eq!(list.reading_order()[1].text, "Before  after.");
    assert_eq!(list.reading_order()[2].text, "Before quote after.");
    assert_eq!(
        list.reading_order()
            .iter()
            .filter(|node| node.role == AccessibleReadingRole::Image)
            .count(),
        3
    );
    assert_no_private_text(&list);
}

#[test]
fn narrow_images_and_math_share_wrapping_without_marker_or_alt_glyphs() {
    let source = "# A [![](wide.png)](https://example.test) $\\frac{x}{y}$ B";
    let mut engine = engine(source);
    resolve(&mut engine, 2400, 100);
    for width in [120.0, 60.0] {
        let list = engine
            .to_styled_display_list(options(width), shape)
            .unwrap();
        let painted = images(&list);
        assert_eq!(painted.len(), 1);
        assert!((painted[0].bounds.width - width).abs() < 0.001);
        assert!((painted[0].bounds.width / painted[0].bounds.height - 24.0).abs() < 0.001);
        assert!(
            list.items()
                .iter()
                .any(|item| matches!(item, DisplayItem::Path(_)))
        );
        for item in list.items() {
            let bounds = match item {
                DisplayItem::Image(image) => image.bounds,
                DisplayItem::Text(text) => text.bounds,
                _ => continue,
            };
            assert!(bounds.x >= -0.001 && bounds.right() <= width + 0.001);
        }
        assert_eq!(list.reading_order()[0].text, "A  \\frac{x}{y} B");
        assert_no_private_text(&list);
    }
}

#[test]
fn absent_host_vertical_metrics_fall_back_only_the_formula() {
    let mut engine = engine("left ![](badge.png) $x$ right");
    resolve(&mut engine, 20, 10);
    let list = engine
        .to_shaped_display_list(options(400.0), measured)
        .unwrap();
    assert_eq!(images(&list).len(), 1);
    assert!(list.items().iter().any(|item| matches!(
        item,
        DisplayItem::Text(text) if text.text == "x" && text.math_fallback.is_some()
    )));
    assert_no_private_text(&list);
}

#[test]
fn image_dimensions_and_generation_changes_reflow_without_new_ownership() {
    let mut engine = engine("# A ![badge](badge.png) end\n\nNext");
    let request = engine.unresolved_assets()[0].clone();
    let initial = engine
        .to_styled_display_list(options(100.0), shape)
        .unwrap();
    resolve(&mut engine, 1000, 20);
    let wide = engine
        .to_styled_display_list(options(100.0), shape)
        .unwrap();
    assert_eq!(images(&wide)[0].request_id, request.id.0);
    assert!(images(&wide)[0].is_resolved);
    assert!(wide.reading_order()[1].bounds.y > initial.reading_order()[1].bounds.y);
    engine.set_generation(request.generation + 1);
    assert_eq!(engine.unresolved_assets().len(), 1);
    assert!(matches!(
        engine.provide_asset(AssetResult {
            request_id: request.id,
            generation: request.generation,
            width: 10,
            height: 10,
            bytes: None,
        }),
        Err(FlowDisplayError::StaleAssetGeneration { .. })
    ));
    let reset = engine
        .to_styled_display_list(options(100.0), shape)
        .unwrap();
    assert_eq!(reset, initial);
    assert_eq!(engine.asset_occurrences().count(), 1);
}

#[test]
fn long_alt_text_is_reading_content_and_does_not_exhaust_shape_windows() {
    let alt = "é".repeat(512);
    let source = format!("left ![{alt}](badge.png) right");
    let mut engine = engine(&source);
    resolve(&mut engine, 16, 8);
    let list = engine
        .to_styled_display_list(
            FlowLayoutOptions {
                max_shape_bytes: 32,
                ..options(240.0)
            },
            shape,
        )
        .unwrap();
    assert_eq!(images(&list).len(), 1);
    assert_eq!(list.reading_order()[0].text, format!("left {alt} right"));
    assert!(list.items().iter().all(|item| !matches!(
        item, DisplayItem::Text(text) if text.text.contains('é')
    )));
    assert_no_private_text(&list);
}

#[test]
fn image_atoms_obey_existing_asset_and_display_limits() {
    let source = "a ![](one.png)![](two.png) b";
    let mut limited = ResumableFlowDisplay::try_with_limits(
        source,
        8,
        0,
        FlowDisplayLimits {
            max_asset_requests: 1,
            ..FlowDisplayLimits::default()
        },
    )
    .unwrap();
    assert!(limited.process_all().is_err());
    assert!(limited.blocks().is_empty());
    assert!(limited.unresolved_assets().is_empty());

    let engine = engine("a ![](one.png) b");
    assert!(matches!(
        engine.to_styled_display_list(
            FlowLayoutOptions {
                max_items: 2,
                ..options(400.0)
            },
            shape,
        ),
        Err(FlowLayoutError::BudgetExceeded("display items"))
    ));
}

#[test]
fn mixed_definition_terms_do_not_leak_images_into_later_plain_terms() {
    let source = "Term ![](term.png)\n: definition ![](definition.png)\n\n\
                  Next term\n: ordinary";
    let mut engine = engine(source);
    assert_eq!(engine.unresolved_assets().len(), 2);
    resolve(&mut engine, 16, 8);
    let list = engine
        .to_styled_display_list(options(400.0), shape)
        .unwrap();
    assert_eq!(images(&list).len(), 2);
    let next = list
        .reading_order()
        .iter()
        .find(|node| node.text == "Next term")
        .unwrap();
    assert!(
        images(&list)
            .iter()
            .all(|image| image.bounds.bottom() <= next.bounds.y)
    );
    assert_no_private_text(&list);
}

#[test]
fn fractional_narrow_images_do_not_round_past_the_admitted_line_width() {
    for (width, natural_width, natural_height) in [(7.7, 14, 8), (3.5, 14, 142)] {
        let mut engine = engine("# ![](picture.png)");
        resolve(&mut engine, natural_width, natural_height);
        let list = engine
            .to_shaped_display_list(options(width), measured)
            .unwrap();
        let painted = images(&list);
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].bounds.width, width);
        assert!(painted[0].bounds.right() <= width);
        assert!(
            (painted[0].bounds.width / painted[0].bounds.height
                - natural_width as f32 / natural_height as f32)
                .abs()
                < 0.00001
        );
        assert_eq!(list.reading_order()[0].text, "");
        assert_no_private_text(&list);
    }
}

#[test]
fn protected_punctuation_fits_with_the_complete_adjacent_image() {
    for source in [
        "# ![x](badge.png)，",
        "| Head |\n| --- |\n| （![x](badge.png)） |",
    ] {
        let mut engine = engine(source);
        resolve(&mut engine, 1000, 20);
        let list = engine.to_styled_display_list(options(50.0), shape).unwrap();
        let painted = images(&list);
        assert_eq!(painted.len(), 1);
        assert!(painted[0].bounds.width > 0.0);
        assert!((painted[0].bounds.width / painted[0].bounds.height - 50.0).abs() < 0.001);
        let mut punctuation = String::new();
        for item in list.items() {
            match item {
                DisplayItem::Text(text) => {
                    assert!(text.bounds.right() <= 50.001);
                    if text.text.chars().any(|ch| matches!(ch, '，' | '（' | '）')) {
                        punctuation.push_str(&text.text);
                        assert!(
                            (text.baseline_y.unwrap() - painted[0].bounds.bottom()).abs() < 0.001
                        );
                    }
                }
                DisplayItem::Image(image) => assert!(image.bounds.right() <= 50.001),
                _ => {}
            }
        }
        assert_eq!(
            punctuation,
            if source.starts_with('#') {
                "，"
            } else {
                "（）"
            }
        );
        assert_no_private_text(&list);
    }
}

#[test]
fn estimate_only_display_keeps_images_and_original_reading_without_font_lookup() {
    let source = "# 頭 ![](head.png) tail\n\n> Before ![badge](body.png) after.\n\n\
                  | H ![](header.png) | Other |\n|---|---|\n\
                  | ![plot](cell.png) text | retained |";
    let mut engine = engine(source);
    assert_eq!(engine.unresolved_assets().len(), 4);
    let ids: BTreeSet<_> = engine.unresolved_assets().iter().map(|r| r.id.0).collect();
    resolve(&mut engine, 40, 20);
    let estimated = engine.to_display_list();
    let measured = engine
        .to_styled_display_list(options(800.0), shape)
        .unwrap();
    let painted = images(&estimated);
    assert_eq!(painted.len(), 4);
    assert_eq!(
        painted
            .iter()
            .map(|image| image.request_id)
            .collect::<BTreeSet<_>>(),
        ids
    );
    assert!(painted.iter().all(|image| image.is_resolved));
    assert_eq!(
        estimated.reading_order().len(),
        measured.reading_order().len()
    );
    for (left, right) in estimated
        .reading_order()
        .iter()
        .zip(measured.reading_order())
    {
        assert_eq!(left.role, right.role);
        assert_eq!(left.text, right.text);
        assert!(!left.text.contains('\u{fffc}'));
        assert_eq!(left.children.len(), right.children.len());
        for (a, b) in left.children.iter().zip(&right.children) {
            assert_eq!(a.text, b.text);
            assert!(!a.text.contains('\u{fffc}'));
        }
    }
    assert_eq!(
        estimated
            .anchors()
            .filter(|anchor| anchor.is_heading)
            .map(|anchor| anchor.anchor_id.as_str())
            .collect::<Vec<_>>(),
        measured
            .anchors()
            .filter(|anchor| anchor.is_heading)
            .map(|anchor| anchor.anchor_id.as_str())
            .collect::<Vec<_>>()
    );
    for image in painted {
        if matches!(image.destination.as_str(), "header.png" | "cell.png") {
            assert!(matches!(
                estimated.hit_test(
                    image.bounds.x + image.bounds.width * 0.5,
                    image.bounds.y + image.bounds.height * 0.5,
                ),
                Some(DisplayItem::Image(hit)) if hit.request_id == image.request_id
            ));
        }
        assert!(
            estimated
                .reading_order()
                .iter()
                .any(|node| node.bounds.contains_point(
                    image.bounds.x + image.bounds.width * 0.5,
                    image.bounds.y + image.bounds.height * 0.5,
                ))
        );
        assert!(image.source_span.slice(source).is_some());
    }
    let mut visible = String::new();
    for item in estimated.items() {
        if let DisplayItem::Text(text) = item {
            assert!(text.font_run.is_none());
            assert!(!text.text.contains('\u{fffc}'));
            visible.push_str(&text.text);
        }
    }
    assert!(visible.contains('頭'));
    assert!(!visible.contains("badge") && !visible.contains("plot"));
    let accent = estimated
        .items()
        .iter()
        .position(|item| {
            matches!(
                item,
                DisplayItem::Vector(vector)
                    if vector.shape == franken_markdown::display::VectorShapeType::CalloutAccentBar
            )
        })
        .unwrap();
    let body_image = estimated
        .items()
        .iter()
        .position(|item| {
            matches!(
                item, DisplayItem::Image(image) if image.destination == "body.png"
            )
        })
        .unwrap();
    assert!(
        accent < body_image,
        "quote decoration must precede its content"
    );
}
