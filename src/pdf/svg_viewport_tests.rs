#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

use super::*;

fn balance(elements: &[SvgElement]) -> (usize, usize) {
    let mut depth = 0usize;
    let mut maximum = 0;
    let mut drawables = 0;
    for element in elements {
        match element {
            SvgElement::PushViewportClip(_) => {
                depth += 1;
                maximum = maximum.max(depth);
            }
            SvgElement::PopViewportClip => {
                assert!(depth > 0, "a scope end must own an earlier start");
                depth -= 1;
            }
            _ => drawables += 1,
        }
    }
    assert_eq!(
        depth, 0,
        "scope recovery must close every admitted viewport"
    );
    (maximum, drawables)
}

#[test]
fn viewport_scope_keeps_the_viewport_transform_separate_from_viewbox_mapping() {
    let image = parse_svg_document(
        r#"<svg width="400" height="200">
        <g transform="translate(7 11)">
          <svg x="25%" y="10%" width="50%" height="25%" transform="scale(2)"
               viewBox="10 20 80 40" preserveAspectRatio="xMaxYMin slice">
            <rect x="10" y="20" width="80" height="40"/>
          </svg>
          <rect width="10" height="10"/>
        </g></svg>"#,
    )
    .unwrap();
    let [
        SvgElement::PushViewportClip(clip),
        SvgElement::Rect(rect),
        SvgElement::PopViewportClip,
        SvgElement::Rect(sibling),
    ] = image.elements.as_slice()
    else {
        panic!("expected a balanced nested viewport and an unclipped sibling")
    };
    assert_eq!(
        *clip,
        [(207.0, 51.0), (607.0, 51.0), (607.0, 151.0), (207.0, 151.0)]
    );
    assert_eq!(rect.style.transform.apply_point(10.0, 20.0), (207.0, 51.0));
    assert_eq!(sibling.style.transform.apply_point(0.0, 0.0), (7.0, 11.0));
    assert_eq!(balance(&image.elements), (1, 2));
}

#[test]
fn viewport_scopes_do_not_reduce_the_document_drawable_budget() {
    let panel = "<svg width=\"10\" height=\"10\"><rect width=\"20\" height=\"20\"/></svg>";
    let mut source = format!(
        "<svg width=\"100\" height=\"100\">{}</svg>",
        panel.repeat(4096)
    );
    let image = parse_svg_document(&source).expect("all 4096 drawables remain admissible");
    assert_eq!(balance(&image.elements), (1, 4096));
    assert_eq!(image.elements.len(), 4096 * 3);
    source.insert_str(source.len() - 6, panel);
    assert!(
        parse_svg_document(&source).is_none(),
        "the old drawable limit still applies"
    );
}

#[test]
fn empty_viewport_events_do_not_turn_an_empty_image_into_a_rendered_figure() {
    assert!(
        parse_svg_document(
            "<svg width=\"100\" height=\"100\"><svg width=\"20\" height=\"20\"></svg></svg>"
        )
        .is_none()
    );
}

#[test]
fn invalid_self_closed_and_overdepth_viewports_restore_the_parent_scope() {
    let nested = "<svg width=\"10\" height=\"10\">";
    let source = format!(
        "<svg width=\"100\" height=\"100\"><svg width=\"0\"><rect width=\"50\" height=\"50\"/></svg><svg width=\"20\" height=\"20\"/>{}<rect width=\"1\" height=\"1\"/>{}<rect width=\"5\" height=\"5\"/></svg>",
        nested.repeat(usize::from(svg_viewport::MAX_DEPTH) + 1),
        "</svg>".repeat(usize::from(svg_viewport::MAX_DEPTH) + 1),
    );
    let image = parse_svg_document(&source).unwrap();
    assert_eq!(
        balance(&image.elements),
        (usize::from(svg_viewport::MAX_DEPTH), 1)
    );
    assert!(matches!(image.elements.last(), Some(SvgElement::Rect(rect))
        if rect.w == 5.0 && rect.style.viewport_clip_depth == 0));
}

fn reusable(body: &str) -> Vec<SvgElement> {
    parse_svg_reusable_body_elements(
        body,
        SvgStyle {
            geometry_viewport: Some(SvgViewport { w: 100.0, h: 100.0 }),
            ..SvgStyle::INITIAL
        },
        None,
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        &[],
        0,
    )
}

#[test]
fn reusable_viewport_scopes_close_on_budget_and_malformed_body_recovery() {
    let rectangle = "<rect width=\"5\" height=\"5\"/>";
    let body = format!("<svg width=\"10\" height=\"10\">{}", rectangle.repeat(1026));
    let elements = reusable(&body);
    // Preserve the existing reusable parser's stop-after-limit recovery.
    assert_eq!(balance(&elements), (1, 1025));
    assert!(matches!(elements.last(), Some(SvgElement::PopViewportClip)));
    let malformed = reusable(&format!("<svg width=\"10\" height=\"10\">{rectangle}<"));
    assert_eq!(balance(&malformed), (1, 1));
    let empty_scopes = reusable(&"<svg width=\"10\" height=\"10\"></svg>".repeat(1100));
    assert_eq!(balance(&empty_scopes), (1, 0));
    assert_eq!(
        empty_scopes.len(),
        2 * 1025,
        "every admitted start has one bounded end"
    );
}

#[test]
fn viewport_depth_limit_travels_through_reused_instance_styles() {
    let source = format!(
        r##"<svg width="100" height="100">
        <defs><g id="panel"><svg width="10" height="10"><rect width="5" height="5"/></svg></g></defs>
        {}<use href="#panel"/>{}<use href="#panel"/>
        </svg>"##,
        "<svg width=\"10\" height=\"10\">".repeat(usize::from(svg_viewport::MAX_DEPTH)),
        "</svg>".repeat(usize::from(svg_viewport::MAX_DEPTH)),
    );
    let image = parse_svg_document(&source).unwrap();
    assert_eq!(
        balance(&image.elements),
        (usize::from(svg_viewport::MAX_DEPTH), 1)
    );
}

#[test]
fn symbol_viewports_share_ancestor_depth_and_recover_from_nonfinite_maps() {
    let source = format!(
        r##"<svg width="100" height="100">
        <defs><symbol id="panel" viewBox="0 0 100 100"><svg width="10" height="10"><rect width="5" height="5"/></svg></symbol></defs>
        {}<use href="#panel"/>{}<use href="#panel"/>
        </svg>"##,
        "<svg width=\"100\" height=\"100\">".repeat(usize::from(svg_viewport::MAX_DEPTH) - 1),
        "</svg>".repeat(usize::from(svg_viewport::MAX_DEPTH) - 1),
    );
    let image = parse_svg_document(&source).unwrap();
    assert_eq!(
        balance(&image.elements),
        (usize::from(svg_viewport::MAX_DEPTH), 1),
        "the symbol's own clip must count before parsing its nested viewport"
    );

    for overflow in ["hidden", "visible"] {
        let source = format!(
            r##"<svg width="100" height="100">
            <defs><symbol id="invalid" viewBox="0 0 1e-38 10" preserveAspectRatio="none" overflow="{overflow}"><rect width="5" height="5"/></symbol></defs>
            <use href="#invalid" width="1e38" height="10"/>
            <rect width="7" height="7"/>
            </svg>"##,
        );
        let image = parse_svg_document(&source).unwrap();
        assert_eq!(balance(&image.elements), (0, 1));
        assert!(matches!(image.elements.as_slice(), [SvgElement::Rect(rect)] if rect.w == 7.0));
    }
}

#[test]
fn viewport_polygon_intersection_rejects_disjoint_rotated_bounds_and_handles_reflections() {
    let diamond = [(0.0, 1.0), (1.0, 0.0), (2.0, 1.0), (1.0, 2.0)];
    let mut disjoint = vec![(0.0, 0.0), (0.4, 0.0), (0.4, 0.4), (0.0, 0.4)];
    svg_viewport::intersect(&mut disjoint, diamond);
    assert!(
        disjoint.is_empty(),
        "AABB overlap cannot authorize an invisible link"
    );
    let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
    for clip in [square, [square[0], square[3], square[2], square[1]]] {
        let mut polygon = vec![(-5.0, 2.0), (5.0, 2.0), (5.0, 8.0), (-5.0, 8.0)];
        svg_viewport::intersect(&mut polygon, clip);
        assert_eq!(
            polygon,
            vec![(0.0, 2.0), (5.0, 2.0), (5.0, 8.0), (0.0, 8.0)]
        );
    }
}
