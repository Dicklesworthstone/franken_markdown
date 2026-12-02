//! Percentage lengths for native SVG element geometry.
//!
//! A viewport basis travels with the inherited parse state, independently of
//! CSS selectors and transforms. Only real SVG viewports and instantiated
//! symbols change it. Resource bodies retain their existing separate units.

use super::{
    SvgRootGeometry, SvgTransform, SvgViewBox, SvgViewport, parse_svg_number,
    parse_svg_preserve_aspect_ratio, parse_svg_view_box, read_svg_number_token, svg_attr,
    svg_view_box_to_viewport_transform,
};

#[derive(Clone, Copy)]
pub(super) enum Axis {
    Horizontal,
    Vertical,
    Diagonal,
}

pub(super) fn viewport(view_box: SvgViewBox) -> SvgViewport {
    SvgViewport {
        w: view_box.w,
        h: view_box.h,
    }
}

pub(super) fn attribute(
    attrs: &[(String, String)],
    name: &str,
    viewport: Option<SvgViewport>,
) -> Option<f32> {
    let axis = match name {
        "x" | "x1" | "x2" | "cx" | "width" | "rx" => Axis::Horizontal,
        "y" | "y1" | "y2" | "cy" | "height" | "ry" => Axis::Vertical,
        "r" => Axis::Diagonal,
        _ => return None,
    };
    length(svg_attr(attrs, name)?, viewport, axis)
}

pub(super) fn length(value: &str, viewport: Option<SvgViewport>, axis: Axis) -> Option<f32> {
    // Pattern/marker bodies are parsed independently, before their reference
    // context is known. Do not replace their existing unit handling with an
    // arbitrary document viewport or change objectBoundingBox semantics.
    let Some(viewport) = viewport else {
        return parse_svg_number(value);
    };
    let value = value.trim();
    let mut end = 0usize;
    read_svg_number_token(value, &mut end)?;
    let unit = value[end..].trim();
    if !unit.starts_with('%') {
        return parse_svg_number(value);
    }
    if unit != "%" {
        return None;
    }
    let number = value[..end].parse::<f32>().ok()?;
    if !number.is_finite()
        || !viewport.w.is_finite()
        || !viewport.h.is_finite()
        || viewport.w <= 0.0
        || viewport.h <= 0.0
    {
        return None;
    }
    let w = f64::from(viewport.w);
    let h = f64::from(viewport.h);
    let basis = match axis {
        Axis::Horizontal => w,
        Axis::Vertical => h,
        Axis::Diagonal => w.hypot(h) / std::f64::consts::SQRT_2,
    };
    // Wider intermediates avoid overflow in the diagonal and in value * basis
    // for large but representable geometry. The returned coordinate is finite.
    let resolved = (f64::from(number) * (basis / 100.0)) as f32;
    resolved.is_finite().then_some(resolved)
}

/// Resolve a nested SVG viewport in the enclosing SVG's coordinate system.
pub(super) fn nested_geometry(
    attrs: &[(String, String)],
    parent: SvgViewport,
) -> Option<SvgRootGeometry> {
    let w = dimension(attrs, "width", Some(parent), parent.w)?;
    let h = dimension(attrs, "height", Some(parent), parent.h)?;
    let view_box = if svg_attr(attrs, "viewbox").is_some() {
        parse_svg_view_box(attrs)?
    } else {
        SvgViewBox {
            x: 0.0,
            y: 0.0,
            w,
            h,
        }
    };
    Some(SvgRootGeometry {
        view_box,
        viewport: SvgViewport { w, h },
        preserve_aspect: parse_svg_preserve_aspect_ratio(svg_attr(attrs, "preserveaspectratio")),
    })
}

/// Place nested SVG content after the element's own transform, using the
/// enclosing viewport for x/y and its viewBox for the inner coordinate map.
/// The root image's placement remains the responsibility of the PDF emitter.
pub(super) fn nested_transform(
    attrs: &[(String, String)],
    parent: SvgViewport,
    geometry: SvgRootGeometry,
    transform: SvgTransform,
) -> Option<SvgTransform> {
    let x = attribute(attrs, "x", Some(parent)).unwrap_or(0.0);
    let y = attribute(attrs, "y", Some(parent)).unwrap_or(0.0);
    let placed =
        transform
            .concat(SvgTransform::translate(x, y))
            .concat(svg_view_box_to_viewport_transform(
                geometry.view_box,
                geometry.viewport,
                geometry.preserve_aspect,
            ));
    [placed.a, placed.b, placed.c, placed.d, placed.e, placed.f]
        .into_iter()
        .all(f32::is_finite)
        .then_some(placed)
}

/// An omitted/auto dimension uses its default; zero/negative or non-finite
/// dimensions suppress only the instance whose viewport they would establish.
pub(super) fn dimension(
    attrs: &[(String, String)],
    name: &str,
    parent: Option<SvgViewport>,
    fallback: f32,
) -> Option<f32> {
    let value = match svg_attr(attrs, name) {
        Some(value) if value.trim() != "auto" => attribute(attrs, name, parent)?,
        _ => fallback,
    };
    (value.is_finite() && value > 0.0).then_some(value)
}

pub(super) fn use_dimension(
    attrs: &[(String, String)],
    symbol_attrs: &[(String, String)],
    name: &str,
    parent: SvgViewport,
) -> Option<f32> {
    let source = match svg_attr(attrs, name) {
        Some(value) if value.trim() != "auto" => attrs,
        _ => symbol_attrs,
    };
    let fallback = if name == "width" { parent.w } else { parent.h };
    dimension(source, name, Some(parent), fallback)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::float_cmp
)]
mod tests {
    use super::super::{PdfSvgImage, SvgElement, SvgRect, parse_svg_attrs, parse_svg_document};
    use super::*;

    fn near(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 0.0001 * expected.abs().max(1.0),
            "expected {expected}, got {actual}"
        );
    }

    fn parsed(source: &str) -> PdfSvgImage {
        parse_svg_document(source).expect("valid vector SVG")
    }

    fn rects(image: &PdfSvgImage) -> Vec<&SvgRect> {
        image
            .elements
            .iter()
            .filter_map(|element| match element {
                SvgElement::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn percentage_lengths_use_axis_and_normalized_diagonal() {
        let basis = Some(SvgViewport { w: 400.0, h: 200.0 });
        assert_eq!(length("-10%", basis, Axis::Horizontal), Some(-40.0));
        assert_eq!(length("25%", basis, Axis::Vertical), Some(50.0));
        assert_eq!(length(" .5e2 % ", basis, Axis::Horizontal), Some(200.0));
        near(length("10%", basis, Axis::Diagonal).unwrap(), 31.622776);
        for (value, expected) in [("12", 12.0), ("1in", 96.0), ("72pt", 96.0)] {
            assert_eq!(length(value, basis, Axis::Horizontal), Some(expected));
        }
        assert_eq!(parse_svg_number("50%"), Some(50.0));
        assert_eq!(length("50%", None, Axis::Horizontal), Some(50.0));
    }

    #[test]
    fn percentage_lengths_reject_nonfinite_and_malformed_values_without_overflow() {
        let basis = Some(SvgViewport { w: 400.0, h: 200.0 });
        for value in ["NaN%", "inf%", "1e39%", "50%%", "25%junk", "%"] {
            assert!(length(value, basis, Axis::Horizontal).is_none(), "{value}");
        }
        let huge = Some(SvgViewport { w: 1e30, h: 2e30 });
        near(length("1%", huge, Axis::Diagonal).unwrap(), 1.5811388e28);
        let maximum = Some(SvgViewport {
            w: f32::MAX,
            h: f32::MAX,
        });
        near(length("100%", maximum, Axis::Diagonal).unwrap(), f32::MAX);
        assert!(length("200%", maximum, Axis::Horizontal).is_none());
    }

    #[test]
    fn shape_percentages_use_viewbox_size_without_adding_its_origin() {
        let image = parsed(
            r#"<svg width="800" height="400" viewBox="40 -20 400 200">
            <rect x="-10%" y="25%" width="75%" height="50%"/>
            <circle cx="50%" cy="50%" r="10%"/>
            <ellipse cx="75%" cy="75%" rx="10%" ry="10%"/>
            <line x1="-10%" y1="-10%" x2="50%" y2="100%" stroke="black"/>
        </svg>"#,
        );
        let rect = rects(&image)[0];
        assert_eq!(
            (rect.x, rect.y, rect.w, rect.h),
            (-40.0, 50.0, 300.0, 100.0)
        );
        let SvgElement::Ellipse(circle) = &image.elements[1] else {
            panic!("circle geometry");
        };
        assert_eq!((circle.cx, circle.cy), (200.0, 100.0));
        near(circle.rx, 31.622776);
        assert_eq!(circle.rx, circle.ry);
        let SvgElement::Ellipse(ellipse) = &image.elements[2] else {
            panic!("ellipse geometry");
        };
        assert_eq!(
            (ellipse.cx, ellipse.cy, ellipse.rx, ellipse.ry),
            (300.0, 150.0, 40.0, 20.0)
        );
        let SvgElement::Line(line) = &image.elements[3] else {
            panic!("line geometry");
        };
        assert_eq!(
            (line.x1, line.y1, line.x2, line.y2),
            (-40.0, -20.0, 200.0, 200.0)
        );
    }

    #[test]
    fn groups_inherit_geometry_basis_independently_of_transforms() {
        let image = parsed(
            r#"<svg width="400" height="200">
            <g transform="scale(2)">
                <rect width="50%" height="50%"/>
            </g>
            <rect width="50%" height="50%"/>
        </svg>"#,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 2);
        for rect in &rectangles {
            assert_eq!((rect.w, rect.h), (200.0, 100.0));
        }
        assert_eq!(
            (
                rectangles[0].style.transform.a,
                rectangles[0].style.transform.d
            ),
            (2.0, 2.0)
        );
        assert!(rectangles[1].style.transform.is_identity());
    }

    #[test]
    fn nested_viewports_scope_percentages_and_restore_the_outer_basis() {
        let image = parsed(
            r#"<svg width="400" height="200">
            <svg width="50%" height="25%">
                <rect width="100%" height="100%"/>
            </svg>
            <svg width="50%" height="50%" viewBox="5 -10 80 40">
                <rect width="50%" height="25%"/>
            </svg>
            <svg width="0" height="50%"><rect width="100%" height="100%"/></svg>
            <svg width="50%" height="-10%"><rect width="100%" height="100%"/></svg>
            <svg width="50%" height="50%" viewBox="0 0 0 100"><rect width="100%" height="100%"/></svg>
            <rect width="50%" height="50%"/>
        </svg>"#,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 3);
        assert_eq!((rectangles[0].w, rectangles[0].h), (200.0, 50.0));
        assert_eq!((rectangles[1].w, rectangles[1].h), (40.0, 10.0));
        assert_eq!((rectangles[2].w, rectangles[2].h), (200.0, 100.0));
    }

    #[test]
    fn symbol_instances_resolve_outer_sizes_before_their_own_percentages() {
        let image = parsed(
            r##"<svg viewBox="0 0 400 200">
            <defs>
                <g id="group"><rect width="50%" height="50%"/></g>
                <symbol id="box" viewBox="0 0 80 40"><rect width="50%" height="50%"/></symbol>
                <symbol id="plain" width="50%" height="50%"><rect width="50%" height="50%"/></symbol>
                <symbol id="empty" viewBox="0 0 0 40"><rect width="50%" height="50%"/></symbol>
            </defs>
            <use href="#group" width="0"/>
            <use href="#box" x="25%" y="25%" width="25%" height="25%"/>
            <use href="#box" width="0" height="40"/>
            <use href="#empty" width="80" height="40"/>
            <use href="#plain" width="25%" height="auto"/>
            <rect width="50%" height="50%"/>
        </svg>"##,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 4);
        assert_eq!((rectangles[0].w, rectangles[0].h), (200.0, 100.0));
        assert_eq!((rectangles[1].w, rectangles[1].h), (40.0, 20.0));
        let transform = rectangles[1].style.transform;
        assert_eq!(
            (transform.a, transform.d, transform.e, transform.f),
            (1.25, 1.25, 100.0, 50.0)
        );
        assert_eq!((rectangles[2].w, rectangles[2].h), (50.0, 50.0));
        assert_eq!((rectangles[3].w, rectangles[3].h), (200.0, 100.0));
    }

    #[test]
    fn nested_viewports_in_reused_groups_and_symbols_restore_their_instance_basis() {
        let image = parsed(
            r##"<svg viewBox="0 0 400 200">
            <defs>
                <g id="tile">
                    <svg width="100" height="50"><rect width="100%" height="100%"/></svg>
                    <rect width="50%" height="50%"/>
                </g>
                <symbol id="icon" viewBox="0 0 80 40">
                    <svg width="50%" height="50%"><rect width="100%" height="100%"/></svg>
                    <svg width="0" height="50%"><rect width="100%" height="100%"/></svg>
                    <rect width="50%" height="50%"/>
                </symbol>
            </defs>
            <use href="#tile"/>
            <use href="#icon" width="80" height="40"/>
        </svg>"##,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 4);
        assert_eq!((rectangles[0].w, rectangles[0].h), (100.0, 50.0));
        assert_eq!((rectangles[1].w, rectangles[1].h), (200.0, 100.0));
        assert_eq!((rectangles[2].w, rectangles[2].h), (40.0, 20.0));
        assert_eq!((rectangles[3].w, rectangles[3].h), (40.0, 20.0));
    }

    #[test]
    fn percentage_image_geometry_is_resolved_before_embedded_asset_sizing() {
        let image = parsed(
            r#"<svg width="400" height="200">
            <image x="25%" y="50%" width="50%" height="25%"
                href="data:image/svg+xml,%3Csvg%20width%3D%2210%22%20height%3D%2210%22%3E%3Crect%20width%3D%2210%22%20height%3D%2210%22%2F%3E%3C%2Fsvg%3E"/>
        </svg>"#,
        );
        let SvgElement::Image(image) = &image.elements[0] else {
            panic!("embedded image geometry");
        };
        assert_eq!(
            (image.x, image.y, image.w, image.h),
            (100.0, 100.0, 200.0, 50.0)
        );
    }

    #[test]
    fn nonpositive_percentage_shape_sizes_do_not_discard_valid_siblings() {
        let image = parsed(
            r#"<svg width="400" height="200">
            <rect width="-10%" height="50%"/>
            <rect width="1e39%" height="50%"/>
            <circle r="0%"/>
            <ellipse rx="10%" ry="-10%"/>
            <rect x="-25%" y="-25%" width="1in" height="72pt"/>
        </svg>"#,
        );
        assert_eq!(image.elements.len(), 1);
        let rect = rects(&image)[0];
        assert_eq!(
            (rect.x, rect.y, rect.w, rect.h),
            (-100.0, -50.0, 96.0, 96.0)
        );
    }
    #[test]
    fn nested_transform_places_viewbox_after_the_elements_own_transform() {
        let parent = SvgViewport { w: 400.0, h: 200.0 };
        for (aspect, expected) in [
            ("xMidYMid meet", (1.25, 1.25, 137.5, -5.0)),
            ("none", (2.5, 1.25, 75.0, -5.0)),
            ("xMaxYMax slice", (2.5, 2.5, 75.0, -80.0)),
        ] {
            let attrs = parse_svg_attrs(&format!(
                r#"x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40" preserveAspectRatio="{aspect}""#
            ));
            let geometry = nested_geometry(&attrs, parent).unwrap();
            let placed =
                nested_transform(&attrs, parent, geometry, SvgTransform::IDENTITY).unwrap();
            assert_eq!((placed.a, placed.d, placed.e, placed.f), expected);
            assert_eq!((placed.b, placed.c), (0.0, 0.0));
        }

        let attrs =
            parse_svg_attrs(r#"x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40""#);
        let geometry = nested_geometry(&attrs, parent).unwrap();
        let outer = SvgTransform::translate(7.0, 11.0).concat(SvgTransform::scale(2.0, 2.0));
        let placed = nested_transform(&attrs, parent, geometry, outer).unwrap();
        assert_eq!(
            (placed.a, placed.d, placed.e, placed.f),
            (2.5, 2.5, 282.0, 1.0)
        );
        assert_eq!(placed.apply_point(10.0, 20.0), (307.0, 51.0));
        assert_eq!(placed.apply_point(90.0, 60.0), (507.0, 151.0));

        let attrs = parse_svg_attrs(r#"x="25%" y="10%" width="50%" height="25%""#);
        let geometry = nested_geometry(&attrs, parent).unwrap();
        let placed = nested_transform(&attrs, parent, geometry, SvgTransform::IDENTITY).unwrap();
        assert_eq!(
            (placed.a, placed.d, placed.e, placed.f),
            (1.0, 1.0, 100.0, 20.0)
        );
    }

    #[test]
    fn nested_svg_placement_restores_parent_transform_and_skips_overflowing_subtrees() {
        let image = parsed(
            r#"<svg width="400" height="200">
            <g transform="translate(7 11)">
                <svg x="25%" y="10%" width="50%" height="25%"
                    viewBox="10 20 80 40" transform="scale(2)">
                    <rect x="10" y="20" width="80" height="40"/>
                </svg>
                <rect width="10" height="10"/>
            </g>
            <svg width="1e30" height="1e30" viewBox="0 0 1e-30 1e-30">
                <rect width="1" height="1"/>
            </svg>
            <rect width="10" height="10"/>
        </svg>"#,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 3);
        let nested = rectangles[0].style.transform;
        assert_eq!(
            (nested.a, nested.d, nested.e, nested.f),
            (2.5, 2.5, 282.0, 1.0)
        );
        assert_eq!(
            rectangles[1].style.transform.apply_point(0.0, 0.0),
            (7.0, 11.0)
        );
        assert!(rectangles[2].style.transform.is_identity());
    }

    #[test]
    fn nested_svg_placement_in_reused_groups_and_symbols_restores_instance_transform() {
        let image = parsed(
            r##"<svg width="400" height="200">
            <defs>
                <g id="tile">
                    <svg x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40">
                        <rect x="10" y="20" width="80" height="40"/>
                    </svg>
                    <svg width="1e30" height="1e30" viewBox="0 0 1e-30 1e-30">
                        <rect width="1" height="1"/>
                    </svg>
                    <rect width="10" height="10"/>
                </g>
                <symbol id="icon" viewBox="0 0 400 200">
                    <svg x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40">
                        <rect x="10" y="20" width="80" height="40"/>
                    </svg>
                </symbol>
            </defs>
            <use href="#tile" x="10" y="5"/>
            <use href="#icon" x="30" y="20" width="400" height="200"/>
            <rect width="10" height="10"/>
        </svg>"##,
        );
        let rectangles = rects(&image);
        assert_eq!(rectangles.len(), 4);
        let group = rectangles[0].style.transform;
        assert_eq!(
            (group.a, group.d, group.e, group.f),
            (1.25, 1.25, 147.5, 0.0)
        );
        assert_eq!(
            rectangles[1].style.transform.apply_point(0.0, 0.0),
            (10.0, 5.0)
        );
        let symbol = rectangles[2].style.transform;
        assert_eq!(
            (symbol.a, symbol.d, symbol.e, symbol.f),
            (1.25, 1.25, 167.5, 15.0)
        );
        assert!(rectangles[3].style.transform.is_identity());
    }
}
