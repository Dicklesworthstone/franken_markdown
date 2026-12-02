//! Percentage SVG geometry must produce the same native PDF as explicit units.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{PdfImageAsset, PdfOptions, render_pdf};

fn render(svg: &str) -> Vec<u8> {
    let options = PdfOptions {
        image_assets: vec![PdfImageAsset::new("geometry.svg", svg.as_bytes())],
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    render_pdf("![Percentage geometry](geometry.svg)", &options).unwrap()
}

fn assert_equivalent(percentages: &str, explicit: &str) {
    let expected = render(explicit);
    let actual = render(percentages);
    assert!(
        String::from_utf8_lossy(&expected).contains("/S /Figure"),
        "the control must render as a native SVG figure"
    );
    assert_eq!(
        actual, expected,
        "percentage geometry changed the rendered PDF"
    );
}

#[test]
fn percentages_match_explicit_shapes_and_links_in_an_offset_viewbox() {
    assert_equivalent(
        r##"<svg width="800" height="400" viewBox="40 -20 400 200">
            <a href="https://example.com/shape">
                <rect x="-10%" y="25%" width="75%" height="50%" fill="#aabbcc"/>
                <circle cx="50%" cy="50%" r="10%" fill="red"/>
                <ellipse cx="75%" cy="75%" rx="10%" ry="10%" fill="blue"/>
                <line x1="-10%" y1="-10%" x2="50%" y2="100%" stroke="black"/>
            </a>
        </svg>"##,
        r##"<svg width="800" height="400" viewBox="40 -20 400 200">
            <a href="https://example.com/shape">
                <rect x="-40" y="50" width="300" height="100" fill="#aabbcc"/>
                <circle cx="200" cy="100" r="31.622776" fill="red"/>
                <ellipse cx="300" cy="150" rx="40" ry="20" fill="blue"/>
                <line x1="-40" y1="-20" x2="200" y2="200" stroke="black"/>
            </a>
        </svg>"##,
    );
}

#[test]
fn percentages_work_without_a_viewbox_and_through_transformed_groups() {
    assert_equivalent(
        r#"<svg width="400" height="200">
            <rect width="100%" height="100%" fill="white"/>
            <g transform="translate(5 10) scale(0.5)">
                <rect x="10%" y="20%" width="50%" height="50%" fill="blue"/>
            </g>
            <rect x="75%" y="50%" width="10%" height="25%" fill="red"/>
        </svg>"#,
        r#"<svg width="400" height="200">
            <rect width="400" height="200" fill="white"/>
            <g transform="translate(5 10) scale(0.5)">
                <rect x="40" y="40" width="200" height="100" fill="blue"/>
            </g>
            <rect x="300" y="100" width="40" height="50" fill="red"/>
        </svg>"#,
    );
}

#[test]
fn nested_svg_percentages_use_their_local_coordinate_dimensions() {
    assert_equivalent(
        r#"<svg width="400" height="200">
            <svg width="50%" height="25%">
                <rect width="100%" height="100%" fill="blue"/>
            </svg>
            <svg width="50%" height="50%" viewBox="0 0 80 40">
                <rect width="50%" height="25%" fill="red"/>
            </svg>
            <rect x="50%" y="50%" width="25%" height="25%" fill="green"/>
        </svg>"#,
        r#"<svg width="400" height="200">
            <svg width="200" height="50">
                <rect width="200" height="50" fill="blue"/>
            </svg>
            <svg width="200" height="100" viewBox="0 0 80 40">
                <rect width="40" height="10" fill="red"/>
            </svg>
            <rect x="200" y="100" width="100" height="50" fill="green"/>
        </svg>"#,
    );
}

#[test]
fn symbol_use_percentages_resolve_at_the_correct_instance_boundary() {
    assert_equivalent(
        r##"<svg width="400" height="200">
            <defs>
                <symbol id="shape" viewBox="0 0 80 40">
                    <rect width="50%" height="50%" fill="blue"/>
                </symbol>
                <symbol id="plain" width="50%" height="50%">
                    <ellipse cx="50%" cy="50%" rx="25%" ry="25%" fill="red"/>
                </symbol>
                <g id="nested">
                    <svg width="25%" height="25%"><rect width="100%" height="100%" fill="green"/></svg>
                    <rect width="50%" height="50%" fill="blue"/>
                </g>
            </defs>
            <use href="#shape" x="25%" y="25%" width="25%" height="25%"/>
            <use href="#plain" width="25%" height="auto"/>
            <use href="#nested"/>
        </svg>"##,
        r##"<svg width="400" height="200">
            <defs>
                <symbol id="shape" viewBox="0 0 80 40">
                    <rect width="40" height="20" fill="blue"/>
                </symbol>
                <symbol id="plain" width="200" height="100">
                    <ellipse cx="50" cy="50" rx="25" ry="25" fill="red"/>
                </symbol>
                <g id="nested">
                    <svg width="100" height="50"><rect width="100" height="50" fill="green"/></svg>
                    <rect width="200" height="100" fill="blue"/>
                </g>
            </defs>
            <use href="#shape" x="100" y="50" width="100" height="50"/>
            <use href="#plain" width="100" height="auto"/>
            <use href="#nested"/>
        </svg>"##,
    );
}

#[test]
fn percentage_embedded_images_match_explicit_image_viewports() {
    let uri = "data:image/svg+xml,%3Csvg%20width%3D%2210%22%20height%3D%2210%22%3E%3Crect%20width%3D%2210%22%20height%3D%2210%22%20fill%3D%22red%22%2F%3E%3C%2Fsvg%3E";
    assert_equivalent(
        &format!(
            r#"<svg width="400" height="200"><image x="25%" y="50%" width="50%" height="25%" preserveAspectRatio="none" href="{uri}"/></svg>"#
        ),
        &format!(
            r#"<svg width="400" height="200"><image x="100" y="100" width="200" height="50" preserveAspectRatio="none" href="{uri}"/></svg>"#
        ),
    );
}

#[test]
fn nested_svg_viewports_match_explicit_meet_none_and_slice_transforms() {
    let children = r#"<a href="https://example.com/nested"><rect x="10" y="20" width="10" height="5" fill="blue"/><text x="10" y="35" font-size="8">Nested</text></a>"#;
    // Explicit visible overflow isolates placement from nested viewport clipping.
    // These matrices follow the independent SVG viewport-to-viewBox equations.
    for (aspect, matrix) in [
        ("xMidYMid meet", "1.25 0 0 1.25 137.5 -5"),
        ("none", "2.5 0 0 1.25 75 -5"),
        ("xMaxYMax slice", "2.5 0 0 2.5 75 -80"),
    ] {
        assert_equivalent(
            &format!(
                r#"<svg width="400" height="200"><svg x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40" preserveAspectRatio="{aspect}" overflow="visible">{children}</svg><circle cx="350" cy="150" r="5" fill="red"/></svg>"#
            ),
            &format!(
                r#"<svg width="400" height="200"><g transform="matrix({matrix})">{children}</g><circle cx="350" cy="150" r="5" fill="red"/></svg>"#
            ),
        );
    }
}

#[test]
fn nested_svg_position_follows_parent_and_authored_transform_order() {
    assert_equivalent(
        r#"<svg width="400" height="200">
            <g transform="translate(7 11)">
                <svg transform="scale(2)" x="25%" y="10%" width="50%" height="25%" viewBox="10 20 80 40" overflow="visible">
                    <circle cx="10" cy="20" r="2" fill="blue"/>
                    <text x="10" y="35" font-size="8">Placed</text>
                </svg>
            </g>
            <svg x="10%" y="50%" width="20%" height="25%" overflow="visible">
                <rect width="100%" height="100%" fill="red"/>
            </svg>
        </svg>"#,
        r#"<svg width="400" height="200">
            <g transform="matrix(2.5 0 0 2.5 282 1)">
                <circle cx="10" cy="20" r="2" fill="blue"/>
                <text x="10" y="35" font-size="8">Placed</text>
            </g>
            <g transform="translate(40 100)">
                <rect width="80" height="50" fill="red"/>
            </g>
        </svg>"#,
    );
}

#[test]
fn nested_svg_in_reused_symbols_gets_instance_placement_and_scale() {
    let children = r#"<a href="https://example.com/reused"><rect x="10" y="20" width="10" height="5" fill="blue"/><text x="10" y="35" font-size="8">Reused</text></a>"#;
    // Both viewports use visible overflow so this byte-for-byte comparison
    // isolates placement against the equivalent unclipped group transforms.
    assert_equivalent(
        &format!(
            r##"<svg width="400" height="200">
                <defs><symbol id="nested" viewBox="0 0 200 100" overflow="visible">
                    <svg x="25%" y="10%" width="50%" height="50%" viewBox="10 20 80 40" overflow="visible">{children}</svg>
                </symbol></defs>
                <use href="#nested" x="50" y="20" width="200" height="100"/>
                <use href="#nested" x="200" y="80" width="100" height="50"/>
            </svg>"##
        ),
        &format!(
            r#"<svg width="400" height="200">
                <g transform="matrix(1.25 0 0 1.25 87.5 5)">{children}</g>
                <g transform="matrix(0.625 0 0 0.625 218.75 72.5)">{children}</g>
            </svg>"#
        ),
    );
}
