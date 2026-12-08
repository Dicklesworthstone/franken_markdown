//! Shared `--theme-color TOKEN=#HEX` palette overrides across HTML and PDF.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{HtmlOptions, PdfOptions, SystemAppearance, Theme, render_html, render_pdf};

const SAMPLE_MD: &str = "# Report Title\n\nSee [details](https://example.com) and `inline_code`.\n\n> Quoted note.\n\n| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n";

#[test]
fn library_theme_color_overrides_move_html_and_pdf_together() {
    let default_html = render_html(SAMPLE_MD, &HtmlOptions::default()).unwrap();
    let default_pdf = render_pdf(SAMPLE_MD, &PdfOptions::default()).unwrap();

    // Empty overrides stay bit-identical to defaults.
    let empty_theme = Theme::default().with_color_overrides([]).unwrap();
    let empty_pdf = render_pdf(
        SAMPLE_MD,
        &PdfOptions {
            theme: empty_theme.clone(),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let empty_html = render_html(
        SAMPLE_MD,
        &HtmlOptions {
            theme: empty_theme,
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert_eq!(default_pdf, empty_pdf);
    assert_eq!(default_html, empty_html);

    // Custom brand tokens update both HTML CSS tokens and emitted PDF bytes.
    let branded = Theme::default()
        .with_color_overrides([
            "fg=#102030",
            "bg=#fbfaf7",
            "accent=#11aa22",
            "code-bg=#eef2f6",
            "quote_bar=#335577",
            "stripe=#f4f7fa",
        ])
        .unwrap();

    let html = render_html(
        SAMPLE_MD,
        &HtmlOptions {
            theme: branded.clone(),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert!(html.contains("#102030"), "HTML should include fg override");
    assert!(html.contains("#fbfaf7"), "HTML should include bg override");
    assert!(
        html.contains("#11aa22"),
        "HTML should include accent override"
    );
    assert!(
        html.contains("#eef2f6"),
        "HTML should include code-bg override"
    );

    let pdf = render_pdf(
        SAMPLE_MD,
        &PdfOptions {
            theme: branded.clone(),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert_ne!(
        default_pdf, pdf,
        "PDF output must reflect ThemeColors overrides"
    );

    // Deterministic output across repeated renders.
    let pdf_again = render_pdf(
        SAMPLE_MD,
        &PdfOptions {
            theme: branded,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert_eq!(pdf, pdf_again);
}

#[test]
fn dark_appearance_theme_color_override_reaches_pdf() {
    let base_dark = Theme::for_appearance(SystemAppearance::Dark);
    let overridden_dark = base_dark
        .clone()
        .with_color_overrides(["accent=#ff8800", "bg=#121820"])
        .unwrap();

    let base_pdf = render_pdf(
        SAMPLE_MD,
        &PdfOptions {
            theme: base_dark,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let overridden_pdf = render_pdf(
        SAMPLE_MD,
        &PdfOptions {
            theme: overridden_dark,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert_ne!(base_pdf, overridden_pdf);
}

#[cfg(feature = "cli")]
#[test]
fn cli_theme_color_updates_pdf_and_html_and_rejects_invalid_inputs() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_fmd");
    let unique = format!(
        "fmd-theme-color-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).unwrap();
    let md_path = dir.join("doc.md");
    let default_pdf = dir.join("default.pdf");
    let branded_pdf = dir.join("branded.pdf");
    let branded_html = dir.join("branded.html");
    std::fs::write(&md_path, SAMPLE_MD).unwrap();

    let st_default = Command::new(bin)
        .args([
            "render",
            "--no-config",
            "--to",
            "pdf",
            "-o",
            default_pdf.to_str().unwrap(),
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        st_default.status.success(),
        "default render failed: {}",
        String::from_utf8_lossy(&st_default.stderr)
    );

    let st_branded_pdf = Command::new(bin)
        .args([
            "render",
            "--no-config",
            "--to",
            "pdf",
            "--theme-color",
            "fg=#102030",
            "--theme-color",
            "bg=#fbfaf7",
            "--theme-color",
            "accent=#11aa22",
            "-o",
            branded_pdf.to_str().unwrap(),
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        st_branded_pdf.status.success(),
        "branded pdf render failed: {}",
        String::from_utf8_lossy(&st_branded_pdf.stderr)
    );
    assert_ne!(
        std::fs::read(&default_pdf).unwrap(),
        std::fs::read(&branded_pdf).unwrap(),
        "--theme-color must change emitted PDF bytes"
    );

    let st_branded_html = Command::new(bin)
        .args([
            "render",
            "--no-config",
            "--to",
            "html",
            "--theme-color",
            "accent=#11aa22",
            "-o",
            branded_html.to_str().unwrap(),
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(st_branded_html.status.success());
    assert!(
        std::fs::read_to_string(&branded_html)
            .unwrap()
            .contains("#11aa22")
    );

    // Planted negative: invalid hex and unknown token must exit 64 cleanly.
    let bad_hex = Command::new(bin)
        .args([
            "render",
            "--no-config",
            "--to",
            "pdf",
            "--theme-color",
            "accent=not-hex",
            "--json",
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_hex.status.code(), Some(64));

    let bad_token = Command::new(bin)
        .args([
            "render",
            "--no-config",
            "--to",
            "pdf",
            "--theme-color",
            "bogus=#112233",
            "--json",
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_token.status.code(), Some(64));

    let _ = std::fs::remove_dir_all(&dir);
}
