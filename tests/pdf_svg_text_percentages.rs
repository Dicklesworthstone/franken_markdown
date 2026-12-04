//! Percentage-positioned SVG labels must retain their native PDF geometry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{PdfImageAsset, PdfOptions, render_pdf};

fn render(source: &str) -> Vec<u8> {
    let options = PdfOptions {
        image_assets: vec![PdfImageAsset::new("labels.svg", source.as_bytes())],
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    render_pdf("![Chart labels](labels.svg)", &options).unwrap()
}

fn equivalent(percentages: &str, explicit: &str) {
    let expected = render(explicit);
    assert!(String::from_utf8_lossy(&expected).contains("/S /Figure"));
    assert_eq!(render(percentages), expected);
}

#[test]
fn positioned_labels_and_links_match_explicit_pdf_coordinates() {
    equivalent(
        r#"<svg width="400" height="200">
            <a href="https://example.com/chart"><g transform="translate(2 3) scale(0.5)">
                <text x="50%" y="50%" dx="5%" dy="-10%" text-anchor="middle">Chart title</text>
                <text><tspan x="25%" y="75%" font-size="20">Axis</tspan></text>
            </g></a>
        </svg>"#,
        r#"<svg width="400" height="200">
            <a href="https://example.com/chart"><g transform="translate(2 3) scale(0.5)">
                <text x="200" y="100" dx="20" dy="-20" text-anchor="middle">Chart title</text>
                <text><tspan x="100" y="150" font-size="20">Axis</tspan></text>
            </g></a>
        </svg>"#,
    );
}

#[test]
fn per_character_and_nested_tspan_positions_match_explicit_pdf() {
    equivalent(
        r#"<svg width="400" height="200">
            <text x="25% 50% 75%" y="50%" dx="1em 2ex 5%" dy="-5% 0 10%" font-size="20">ABC</text>
            <text font-size="12"><tspan x="25%" y="75%" font-size="40"><tspan dx="10%" dy="5%">Nested</tspan></tspan></text>
        </svg>"#,
        r#"<svg width="400" height="200">
            <text x="100 200 300" y="100" dx="20 20 20" dy="-10 0 20" font-size="20">ABC</text>
            <text font-size="12"><tspan x="100" y="150" font-size="40"><tspan dx="40" dy="10">Nested</tspan></tspan></text>
        </svg>"#,
    );
}

#[test]
fn reused_labels_get_each_symbol_instance_viewport() {
    // Symbol instances clip to their viewport since 004abe06. Visible overflow
    // keeps this byte-for-byte comparison about placement against the
    // equivalent unclipped text, as in pdf_svg_percentage_geometry.rs.
    equivalent(
        r##"<svg width="400" height="200">
            <defs><symbol id="label" overflow="visible"><text x="50%" y="50%">Instance</text></symbol></defs>
            <use href="#label" width="100" height="40"/>
            <use href="#label" x="150" width="200" height="80"/>
        </svg>"##,
        r#"<svg width="400" height="200">
            <text x="50" y="20">Instance</text>
            <g transform="translate(150 0)"><text x="100" y="40">Instance</text></g>
        </svg>"#,
    );
}
