//! Execute the appearance-aware browser bindings against the native renderer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::{FontFamily, SystemAppearance};

const SOURCE: &str = "# Appearance\n\nStyled **bold** and [link](https://example.com).\n\n```rust\nlet answer = 42;\n```\n\n| Item | Value |\n| --- | --- |\n| a | b |\n";
const PRESETS: [SystemAppearance; 6] = [
    SystemAppearance::Auto,
    SystemAppearance::Light,
    SystemAppearance::Dark,
    SystemAppearance::Charcoal,
    SystemAppearance::HighContrastLight,
    SystemAppearance::HighContrastDark,
];

fn native_options(appearance: SystemAppearance) -> WasmRenderOptions {
    WasmRenderOptions {
        theme: Theme::for_appearance(appearance)
            .with_font(FontFamily::Serif)
            .with_dark_mode(DarkModePolicy::Disabled),
        font_scale: Some(1.125),
        ..WasmRenderOptions::default()
    }
}

fn html(appearance: Option<&str>) -> FmdRenderResult {
    render_html_configured_appearance(
        SOURCE,                        // markdown
        Some("serif".into()),          // font
        Some("disabled".into()),       // dark_mode
        None,                          // title
        None,                          // custom_css
        false,                         // allow_raw_html
        Some(1.125),                   // font_scale
        Vec::new(),                    // body_regular
        Vec::new(),                    // body_bold
        Vec::new(),                    // body_italic
        Vec::new(),                    // body_bold_italic
        Vec::new(),                    // mono_regular
        Vec::new(),                    // font_weights
        Vec::new(),                    // image_destinations
        Vec::new(),                    // image_bytes_flat
        Vec::new(),                    // image_bytes_lengths
        None,                          // lang
        false,                         // toc
        None,                          // toc_depth
        None,                          // html_font_format
        None,                          // font_embedding
        None,                          // authoring_profile
        None,                          // author
        appearance.map(str::to_owned), // appearance
    )
    .unwrap()
}

fn pdf(appearance: Option<&str>) -> FmdRenderResult {
    render_pdf_configured_appearance(
        SOURCE,                        // markdown
        Some("serif".into()),          // font
        Some("disabled".into()),       // dark_mode
        None,                          // title
        None,                          // author
        None,                          // metadata_epoch_seconds
        false,                         // allow_raw_html
        false,                         // code_line_numbers
        Vec::new(),                    // image_destinations
        Vec::new(),                    // image_bytes_flat
        Vec::new(),                    // image_bytes_lengths
        Vec::new(),                    // body_regular
        Vec::new(),                    // body_bold
        Vec::new(),                    // body_italic
        Vec::new(),                    // body_bold_italic
        Vec::new(),                    // mono_regular
        Vec::new(),                    // font_weights
        None,                          // base_font_size
        None,                          // heading_scale
        None,                          // table_font_size
        false,                         // page_numbers
        Some(1.125),                   // font_scale
        None,                          // lang
        false,                         // toc
        None,                          // toc_depth
        None,                          // fit_to_pages
        false,                         // microtype_protrusion
        Vec::new(),                    // page_geometry
        Vec::new(),                    // running_slots
        false,                         // header_rule
        false,                         // footer_rule
        false,                         // skip_first_page
        Vec::new(),                    // running_image_destinations
        Vec::new(),                    // running_image_positions
        Vec::new(),                    // running_image_heights
        None,                          // typography
        "off",                         // profile
        false,                         // strict
        None,                          // baseline_grid_pt
        None,                          // authoring_profile
        appearance.map(str::to_owned), // appearance
    )
    .unwrap()
}

fn svg(appearance: Option<&str>) -> FmdRenderResult {
    render_svg_configured_appearance(
        SOURCE,                        // markdown
        Some("serif".into()),          // font
        Some("disabled".into()),       // dark_mode
        Some(1.125),                   // font_scale
        None,                          // max_width_pt
        Vec::new(),                    // image_destinations
        Vec::new(),                    // image_bytes_flat
        Vec::new(),                    // image_bytes_lengths
        Vec::new(),                    // body_regular
        Vec::new(),                    // body_bold
        Vec::new(),                    // body_italic
        Vec::new(),                    // body_bold_italic
        Vec::new(),                    // mono_regular
        Vec::new(),                    // font_weights
        None,                          // authoring_profile
        false,                         // toc
        None,                          // toc_depth
        appearance.map(str::to_owned), // appearance
    )
    .unwrap()
}

fn epub(appearance: Option<&str>) -> FmdRenderResult {
    render_epub_configured_appearance(
        SOURCE,                        // markdown
        Some("serif".into()),          // font
        Some("disabled".into()),       // dark_mode
        None,                          // title
        None,                          // lang
        Some(1.125),                   // font_scale
        None,                          // custom_css
        false,                         // toc
        None,                          // toc_depth
        Vec::new(),                    // image_destinations
        Vec::new(),                    // image_bytes_flat
        Vec::new(),                    // image_bytes_lengths
        Vec::new(),                    // body_regular
        Vec::new(),                    // body_bold
        Vec::new(),                    // body_italic
        Vec::new(),                    // body_bold_italic
        Vec::new(),                    // mono_regular
        Vec::new(),                    // font_weights
        None,                          // font_embedding
        None,                          // authoring_profile
        None,                          // author
        appearance.map(str::to_owned), // appearance
    )
    .unwrap()
}

fn verify(appearance: Option<&str>) -> String {
    verify_pdf_configured_appearance(
        SOURCE,                        // markdown
        Some("serif".into()),          // font
        Some("disabled".into()),       // dark_mode
        None,                          // title
        None,                          // author
        None,                          // metadata_epoch_seconds
        false,                         // allow_raw_html
        false,                         // code_line_numbers
        Vec::new(),                    // image_destinations
        Vec::new(),                    // image_bytes_flat
        Vec::new(),                    // image_bytes_lengths
        Vec::new(),                    // body_regular
        Vec::new(),                    // body_bold
        Vec::new(),                    // body_italic
        Vec::new(),                    // body_bold_italic
        Vec::new(),                    // mono_regular
        Vec::new(),                    // font_weights
        None,                          // base_font_size
        None,                          // heading_scale
        None,                          // table_font_size
        false,                         // page_numbers
        Some(1.125),                   // font_scale
        None,                          // lang
        false,                         // toc
        None,                          // toc_depth
        None,                          // fit_to_pages
        false,                         // microtype_protrusion
        Vec::new(),                    // page_geometry
        Vec::new(),                    // running_slots
        false,                         // header_rule
        false,                         // footer_rule
        false,                         // skip_first_page
        Vec::new(),                    // running_image_destinations
        Vec::new(),                    // running_image_positions
        Vec::new(),                    // running_image_heights
        None,                          // typography
        None,                          // baseline_grid_pt
        None,                          // authoring_profile
        appearance.map(str::to_owned), // appearance
    )
    .unwrap()
}

#[test]
fn appearance_admission_is_canonical_and_preserves_omission() {
    assert_eq!(parse_appearance(None), Ok(None));
    for preset in PRESETS {
        assert_eq!(parse_appearance(Some(preset.as_str())), Ok(Some(preset)));
    }
    for invalid in [
        "",
        " ",
        "Dark",
        "high_contrast_dark",
        "dark ",
        "system",
        "2b",
    ] {
        assert!(parse_appearance(Some(invalid)).is_err(), "{invalid:?}");
    }
}

#[test]
fn appearance_selection_preserves_independent_render_settings() {
    let mut options = native_options(SystemAppearance::Auto);
    options.theme.spacing.line_height = 2.0;
    options.theme.page.margins.top_pt = 37.0;
    options.theme.page.margins.right_pt = 43.0;
    options.title = Some("Publication".into());
    options.profile = Some(crate::Profile::CommonMarkGfm);
    let original = options.clone();
    apply_appearance(&mut options, None);
    assert_eq!(options.theme, original.theme);
    for preset in PRESETS.into_iter().rev() {
        apply_appearance(&mut options, Some(preset));
        let expected = Theme::for_appearance(preset);
        assert_eq!(options.theme.appearance, preset);
        assert_eq!(options.theme.colors, expected.colors);
        assert_eq!(options.theme.dark_colors, expected.dark_colors);
        assert_eq!(options.theme.font, original.theme.font);
        assert_eq!(options.theme.dark_mode, original.theme.dark_mode);
        assert_eq!(options.theme.page, original.theme.page);
        assert_eq!(options.theme.spacing, original.theme.spacing);
        assert_eq!(options.theme.code_ligatures, original.theme.code_ligatures);
        assert_eq!(options.font_scale, original.font_scale);
        assert_eq!(options.title, original.title);
        assert_eq!(options.profile, original.profile);
    }
    assert_eq!(
        options.theme, original.theme,
        "auto must clear fixed palettes"
    );
}

#[test]
fn appearance_aware_bindings_keep_exact_omitted_output() {
    let expected = native_options(SystemAppearance::Auto);
    assert_eq!(
        html(None).bytes(),
        wasm::render_html(SOURCE, &expected).unwrap().bytes
    );
    assert_eq!(
        pdf(None).bytes(),
        wasm::render_pdf(SOURCE, &expected).unwrap().bytes
    );
    assert_eq!(
        svg(None).bytes(),
        super::svg::render_with_options(SOURCE, &expected, 612.0)
            .unwrap()
            .bytes()
    );
    assert_eq!(
        epub(None).bytes(),
        crate::render_epub(&crate::parse_markdown(SOURCE), &expected.html_options()).unwrap()
    );
    let report =
        crate::verify::verify_pdf_result(&crate::parse_markdown(SOURCE), &expected.pdf_options())
            .unwrap();
    assert_eq!(verify(None), crate::verify::to_json(&report));
}

#[test]
fn all_browser_formats_use_the_exact_native_appearance() {
    for preset in PRESETS {
        let options = native_options(preset);
        let appearance = Some(preset.as_str());
        assert_eq!(
            html(appearance).bytes(),
            wasm::render_html(SOURCE, &options).unwrap().bytes,
            "HTML {preset:?}"
        );
        assert_eq!(
            pdf(appearance).bytes(),
            wasm::render_pdf(SOURCE, &options).unwrap().bytes,
            "PDF {preset:?}"
        );
        assert_eq!(
            svg(appearance).bytes(),
            super::svg::render_with_options(SOURCE, &options, 612.0)
                .unwrap()
                .bytes(),
            "SVG {preset:?}"
        );
        assert_eq!(
            epub(appearance).bytes(),
            crate::render_epub(&crate::parse_markdown(SOURCE), &options.html_options()).unwrap(),
            "EPUB {preset:?}"
        );
        let report = crate::verify::verify_pdf_result(
            &crate::parse_markdown(SOURCE),
            &options.pdf_options(),
        )
        .unwrap();
        assert_eq!(
            verify(appearance),
            crate::verify::to_json(&report),
            "verification {preset:?}"
        );
    }
    // Explicit presets must reach the actual emitted output, not just a receipt.
    assert_ne!(html(Some("light")).bytes(), html(Some("dark")).bytes());
    assert_ne!(pdf(Some("light")).bytes(), pdf(Some("charcoal")).bytes());
    assert_ne!(
        svg(Some("light")).bytes(),
        svg(Some("high-contrast-dark")).bytes()
    );
    assert_ne!(
        epub(Some("light")).bytes(),
        epub(Some("high-contrast-dark")).bytes()
    );
}
