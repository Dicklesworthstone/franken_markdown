//! Native SVG intrinsic sizes must publish the same geometry as explicit browser sizes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{
    PdfImageAsset, PdfOptions, PdfRunningImage, PdfRunningImagePosition, render_pdf,
};

fn image(attributes: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" {attributes}><rect width=\"240\" height=\"120\" fill=\"#125abc\"/></svg>"
    )
}

fn options(attributes: &str) -> PdfOptions {
    PdfOptions {
        image_assets: vec![PdfImageAsset::new("image", image(attributes).into_bytes())],
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    }
}

#[test]
fn intrinsic_figures_publish_the_same_pdf_as_explicit_browser_dimensions() {
    for (intrinsic, explicit) in [
        (r#"width="100%" height="60""#, r#"width="120" height="60""#),
        (r#"width="120" height="100%""#, r#"width="120" height="60""#),
        (r#"width="120""#, r#"width="120" height="60""#),
        (r#"height="60""#, r#"width="120" height="60""#),
        (r#"width="50%" height="75%""#, r#"width="240" height="120""#),
        (r#"width="1in" height="100%""#, r#"width="96" height="48""#),
    ] {
        let actual_options = options(&format!(r#"{intrinsic} viewBox="0 0 240 120""#));
        let expected_options = options(&format!(r#"{explicit} viewBox="0 0 240 120""#));
        let source = "![Intrinsic figure](image)\n\nBefore ![Inline figure](image) after.\n";
        let actual = render_pdf(source, &actual_options).unwrap();
        let expected = render_pdf(source, &expected_options).unwrap();
        assert!(
            actual == expected,
            "standalone and inline PDF figures must match explicit browser dimensions: {intrinsic}"
        );
    }
}

#[test]
fn intrinsic_running_artwork_publishes_with_the_correct_aspect_ratio() {
    let mut actual_options = options(r#"width="100%" height="60" viewBox="0 0 240 120""#);
    let mut expected_options = options(r#"width="120" height="60" viewBox="0 0 240 120""#);
    for options in [&mut actual_options, &mut expected_options] {
        options.running.header.image = Some(PdfRunningImage {
            dest: "image".into(),
            position: PdfRunningImagePosition::Left,
            height_pt: Some(16),
        });
        options.running.footer.image = Some(PdfRunningImage {
            dest: "image".into(),
            position: PdfRunningImagePosition::Right,
            height_pt: Some(16),
        });
    }
    let actual = render_pdf("Body paragraph.", &actual_options).unwrap();
    let expected = render_pdf("Body paragraph.", &expected_options).unwrap();
    assert!(
        actual == expected,
        "header and footer artwork must use the inferred viewport"
    );
}
