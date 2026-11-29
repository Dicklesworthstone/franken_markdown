//! Native execution of the additive editable-publication appearance binding.
//! Saved-file editing and printing are exercised by the JavaScript controller
//! tests; these checks inspect the actual initial renderer and serialized data.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{
    FmdRenderResult, render_interactive_html_configured,
    render_interactive_html_configured_appearance, render_interactive_html_configured_profiled,
};
use crate::{Profile, SystemAppearance};

const SOURCE: &str = "# Palette\n\n*Term\n: definition*\n\n<!-- pagebreak -->\n\nTail.\n";
const PRESENTATION: &str = "<script type=\"application/json\" id=\"fmd-presentation\">";

fn render(appearance: Option<&str>, profile: Option<Profile>) -> FmdRenderResult {
    render_interactive_html_configured_appearance(
        SOURCE,
        Some("serif".into()),
        None,
        Some("Palette <owner>".into()),
        None,
        false,
        Some(1.25),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some("fr".into()),
        true,
        Some(2),
        Some("ttf".into()),
        profile.map(|value| value.as_str().to_owned()),
        appearance.map(str::to_owned),
    )
    .unwrap()
}

fn html(result: &FmdRenderResult) -> String {
    String::from_utf8(result.bytes()).unwrap()
}

fn frame(html: &str) -> String {
    html.split_once("<iframe data-fmd-styled-preview")
        .unwrap()
        .1
        .split_once(" srcdoc=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn manifest(html: &str) -> &str {
    html.split_once(PRESENTATION)
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0
}

#[test]
fn every_preset_reaches_initial_preview_and_saved_presentation() {
    for (preset, background, foreground) in [
        (SystemAppearance::Auto, "#ffffff", "#1f2328"),
        (SystemAppearance::Light, "#ffffff", "#1f2328"),
        (SystemAppearance::Dark, "#0d1117", "#e6edf3"),
        (SystemAppearance::Charcoal, "#1a1d21", "#e6edf3"),
        (SystemAppearance::HighContrastLight, "#ffffff", "#000000"),
        (SystemAppearance::HighContrastDark, "#000000", "#ffffff"),
    ] {
        let result = render(Some(preset.as_str()), None);
        assert_eq!(result.format(), "interactive-html");
        assert_eq!(result.mime_type(), "text/html; charset=utf-8");
        assert_eq!(result.source_length(), SOURCE.len());
        let output = html(&result);
        let initial = frame(&output);
        assert!(
            initial.contains(&format!("--fmd-bg: {background};")),
            "{preset:?}"
        );
        assert!(
            initial.contains(&format!("--fmd-fg: {foreground};")),
            "{preset:?}"
        );
        assert!(initial.contains("--fmd-base: 20px"));
        assert!(initial.contains("<html lang=\"fr\">"));
        assert!(initial.contains("<title>Palette &lt;owner&gt;</title>"));
        assert!(initial.contains("<nav class=\"toc\">"));
        assert!(initial.contains("href=\"#palette\""));
        assert!(initial.contains("<dl>"), "omitted grammar keeps extensions");
        assert_eq!(
            initial.contains("@media (prefers-color-scheme: dark)"),
            preset == SystemAppearance::Auto,
            "fixed publication palettes ignore host media state"
        );
        let saved = manifest(&output);
        assert_eq!(
            saved.contains(&format!("\"appearance\":\"{}\"", preset.as_str())),
            preset != SystemAppearance::Auto,
            "the saved editor must retain fixed palettes independently of its chrome"
        );
        assert!(saved.contains("\"toc\":true,\"tocDepth\":2"));
        assert_eq!(output.matches(PRESENTATION).count(), 1);
        assert!(output.contains("sandbox=\"allow-same-origin allow-modals\""));
    }
}

#[test]
fn automatic_and_omitted_appearance_keep_existing_profiled_publication_bytes() {
    let legacy = render_interactive_html_configured_profiled(
        SOURCE,
        Some("serif".into()),
        None,
        Some("Palette <owner>".into()),
        None,
        false,
        Some(1.25),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some("fr".into()),
        true,
        Some(2),
        Some("ttf".into()),
        Some("commonmark-gfm".into()),
    )
    .unwrap();
    for appearance in [None, Some("auto")] {
        let result = render(appearance, Some(Profile::CommonMarkGfm));
        assert_eq!(result.bytes(), legacy.bytes());
        let output = html(&result);
        assert!(!manifest(&output).contains("\"appearance\""));
        assert!(!frame(&output).contains("<dl>"));
        assert!(frame(&output).contains("<em>Term\n: definition</em>"));
        assert!(output.contains(
            "id=\"fmd-authoring-profile\">{\"version\":1,\"profile\":\"commonmark-gfm\"}"
        ));
    }
    let simple = render_interactive_html_configured(SOURCE, None, None, None, None, None).unwrap();
    assert!(!html(&simple).contains(PRESENTATION));
    assert!(!html(&simple).contains("<iframe data-fmd-styled-preview"));
}

#[test]
fn fixed_appearance_retains_custom_css_resources_profile_and_lossless_source() {
    let source = "\u{feff}# Owner\r\n\r\n![Plot](plot.svg)\r\n\r\n*Term\r\n: definition*\r\n\0\t\u{2028}\u{2029}";
    let image = br##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="2" height="1" fill="#123456"/></svg>"##;
    let css =
        ".fmd { color: #123456; } @media (prefers-color-scheme: dark) { .fmd { color: #abcdef; } }";
    let result = render_interactive_html_configured_appearance(
        source,
        None,
        Some("disabled".into()),
        None,
        Some(css.into()),
        false,
        None,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        vec!["plot.svg".into()],
        image.to_vec(),
        vec![u32::try_from(image.len()).unwrap()],
        None,
        false,
        None,
        Some("ttf".into()),
        Some("commonmark-gfm".into()),
        Some("charcoal".into()),
    )
    .unwrap();
    let output = html(&result);
    let initial = frame(&output);
    assert!(
        initial.contains(css),
        "caller CSS still replaces renderer CSS"
    );
    assert!(initial.contains("data:image/svg+xml;base64,"));
    assert!(!initial.contains("<dl>"));
    assert!(manifest(&output).contains("\"appearance\":\"charcoal\""));
    assert!(output.contains("id=\"fmd-image-assets\">[[\"plot.svg\",\"data:image/svg+xml;base64,"));
    assert!(
        output.contains(
            "id=\"fmd-authoring-profile\">{\"version\":1,\"profile\":\"commonmark-gfm\"}"
        )
    );
    let saved_source = output
        .split_once("id=\"fmd-raw-source\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert!(saved_source.starts_with("\"\u{feff}# Owner\\u000d\\u000a"));
    assert!(saved_source.ends_with("\\u0000\\u0009\\u2028\\u2029\""));
    assert_eq!(result.source_length(), source.len());
}
