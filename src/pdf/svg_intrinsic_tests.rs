//! Intrinsic image dimensions must agree with the browser SVG admission path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn image(attributes: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" {attributes}><rect width=\"240\" height=\"120\" fill=\"#125abc\"/></svg>"
    )
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= expected.abs() * 0.000_01,
        "actual {actual}, expected {expected}"
    );
}

#[test]
fn intrinsic_root_dimensions_follow_the_view_box_aspect_ratio() {
    // Expected sizes are the existing browser parseStaticSvg contract. Keep
    // fractional vector dimensions here; only the browser raster rounds them.
    for (attributes, width, height) in [
        ("", 240.0, 120.0),
        (r#"width="120""#, 120.0, 60.0),
        (r#"height="60""#, 120.0, 60.0),
        (r#"width="100%" height="60""#, 120.0, 60.0),
        (r#"width="120" height="100%""#, 120.0, 60.0),
        (r#"width="50%" height="75%""#, 240.0, 120.0),
        (r#"width="50%""#, 240.0, 120.0),
        (r#"height="75%""#, 240.0, 120.0),
        (r#"width="1in" height="100%""#, 96.0, 48.0),
        (r#"width="100%" height="36pt""#, 96.0, 48.0),
        (r#"width="12.25""#, 12.25, 6.125),
    ] {
        let source = image(&format!(r#"{attributes} viewBox="-20 10 240 120""#));
        let parsed = parse_svg_document(&source).expect("intrinsic SVG must remain renderable");
        near(parsed.viewport.w, width);
        near(parsed.viewport.h, height);
        near(parsed.view_box.x, -20.0);
        near(parsed.view_box.y, 10.0);
        near(parsed.view_box.w, 240.0);
        near(parsed.view_box.h, 120.0);
        assert_eq!(parsed.elements.len(), 1);
    }
}

#[test]
fn explicit_absolute_root_sizes_and_aspect_policies_remain_unchanged() {
    for (width, height) in [
        ("96", "48"),
        ("96px", "48px"),
        ("1in", ".5in"),
        ("2.54cm", "1.27cm"),
        ("25.4mm", "12.7mm"),
        ("101.6q", "50.8q"),
        ("72pt", "36pt"),
        ("6pc", "3pc"),
        ("1IN", ".5IN"),
    ] {
        for view_box in ["", r#"viewBox="0 0 200 200""#] {
            for (aspect, mode, align_x, align_y) in [
                ("none", SvgAspectScaleMode::None, 0.0, 0.0),
                ("xMinYMin meet", SvgAspectScaleMode::Meet, 0.0, 0.0),
                ("xMaxYMax slice", SvgAspectScaleMode::Slice, 1.0, 1.0),
            ] {
                let attributes = parse_svg_attrs(&format!(
                    r#"width="{width}" height="{height}" {view_box} preserveAspectRatio="{aspect}""#
                ));
                let geometry = parse_svg_root_geometry(&attributes).unwrap();
                near(geometry.viewport.w, 96.0);
                near(geometry.viewport.h, 48.0);
                assert!(geometry.preserve_aspect.mode == mode);
                assert_eq!(geometry.preserve_aspect.align_x, align_x);
                assert_eq!(geometry.preserve_aspect.align_y, align_y);
                if view_box.is_empty() {
                    near(geometry.view_box.w, 96.0);
                    near(geometry.view_box.h, 48.0);
                } else {
                    near(geometry.view_box.w, 200.0);
                    near(geometry.view_box.h, 200.0);
                }
            }
        }
    }
}

#[test]
fn unresolved_intrinsic_dimensions_require_a_view_box() {
    for attributes in [
        "",
        r#"width="120""#,
        r#"height="60""#,
        r#"width="100%" height="60""#,
        r#"width="120" height="100%""#,
        r#"width="50%" height="75%""#,
    ] {
        assert!(
            parse_svg_document(&image(attributes)).is_none(),
            "{attributes}"
        );
    }
}

#[test]
fn intrinsic_ratio_avoids_intermediate_float_overflow_and_underflow() {
    for value in ["1e30", "1e-30"] {
        for dimension in ["width", "height"] {
            let attributes = parse_svg_attrs(&format!(
                r#"{dimension}="{value}" viewBox="0 0 {value} {value}""#
            ));
            let geometry = parse_svg_root_geometry(&attributes).unwrap();
            let expected = value.parse::<f32>().unwrap();
            near(geometry.viewport.w, expected);
            near(geometry.viewport.h, expected);
        }
    }
    for attributes in [
        r#"width="1e30" viewBox="0 0 1e-30 1e30""#,
        r#"height="1e30" viewBox="0 0 1e30 1e-30""#,
        r#"width="1e-30" viewBox="0 0 1e30 1e-30""#,
        r#"height="1e-30" viewBox="0 0 1e-30 1e30""#,
    ] {
        assert!(parse_svg_root_geometry(&parse_svg_attrs(attributes)).is_none());
    }
}
