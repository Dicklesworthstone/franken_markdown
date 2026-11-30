//! SVG labels share the same viewport units as their surrounding shapes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn texts(source: &str) -> Vec<SvgText> {
    parse_svg_document(source)
        .expect("valid SVG with selectable text")
        .elements
        .into_iter()
        .filter_map(|element| match element {
            SvgElement::Text(text) => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn coordinates_and_offsets_use_viewbox_axes_without_its_origin() {
    let runs = texts(
        r#"<svg width="800" height="400" viewBox="40 -20 400 200">
            <text x="50%" y="50%" dx="10%" dy="-25%" font-size="20">Label</text>
        </svg>"#,
    );
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].x, runs[0].y), (240.0, 50.0));
}

#[test]
fn tspan_font_sizes_do_not_change_percentage_positions() {
    let runs = texts(
        r#"<svg width="400" height="200">
            <text font-size="12"><tspan x="25%" y="50%" font-size="40">
                <tspan dx="10%" dy="5%">Nested</tspan>
            </tspan></text>
        </svg>"#,
    );
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].x, runs[0].y, runs[0].font_size),
        (140.0, 110.0, 40.0)
    );
}

#[test]
fn per_character_lists_mix_viewport_and_font_relative_lengths() {
    let runs = texts(
        r#"<svg width="400" height="200">
            <text x="25% 50% 75%" y="50%" dx="1em 2ex 5%" dy="-5% 0 10%" font-size="20">ABC</text>
        </svg>"#,
    );
    assert_eq!(runs.len(), 3);
    assert_eq!((runs[0].x, runs[0].y), (120.0, 90.0));
    assert_eq!((runs[1].x, runs[1].y), (220.0, 90.0));
    assert_eq!((runs[2].x, runs[2].y), (320.0, 110.0));
}

#[test]
fn position_lists_remain_bounded_and_drop_nonfinite_values() {
    let attrs = parse_svg_attrs(r#"x="1e39% 50%" y="50%junk 25%" dx="1e38em 5%""#);
    let positions =
        parse_svg_text_position_lists(&attrs, 20.0, Some(SvgViewport { w: 400.0, h: 200.0 }));
    assert_eq!(positions.x, [200.0]);
    assert_eq!(positions.y, [50.0]);
    assert_eq!(positions.dx, [20.0]);
    let repeated = "50% ".repeat(300);
    let values = parse_svg_text_position_list(
        &repeated,
        20.0,
        Some(SvgViewport { w: 400.0, h: 200.0 }),
        svg_geometry::Axis::Horizontal,
        false,
    );
    assert_eq!(values.len(), 256);
    assert!(values.iter().all(|value| *value == 200.0));
}
