//! End-to-end library and CLI tests for shared `--theme-color` palette overrides
//! across HTML, PDF, EPUB, and SVG.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{
    HtmlOptions, PdfOptions, SvgOptions, SystemAppearance, Theme, parse_markdown, render_epub,
    render_html_document, render_pdf_document, render_svg,
};

const SAMPLE_MD: &str = "\
# Brand Guide

Read [our docs](https://example.com) and run `cargo test`.

> A highlighted quotation block.

| Key | Value |
| --- | ----- |
| A   | 1     |
| B   | 2     |

---

```rust
fn main() {
    let x = 42;
}
```
";

/// Decode PDF page content streams so tests inspect actual painted RGB operators.
fn pdf_page_streams(pdf: &[u8]) -> String {
    let mut combined = String::new();
    for reference in String::from_utf8_lossy(pdf).split("/Contents ").skip(1) {
        let number = reference.split_whitespace().next().unwrap();
        let header = format!("\n{number} 0 obj\n");
        let offset = pdf
            .windows(header.len())
            .position(|part| part == header.as_bytes())
            .unwrap()
            + header.len();
        let object = &pdf[offset..];
        let start = object
            .windows(8)
            .position(|part| part == b"\nstream\n")
            .unwrap();
        let dict = std::str::from_utf8(&object[..start]).unwrap();
        let length: usize = dict
            .split_once("/Length ")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let stream = &object[start + 8..start + 8 + length];
        if dict.contains("/FlateDecode") {
            let decoded = franken_markdown::zlib_decompress(stream, 1 << 24).unwrap();
            combined.push_str(std::str::from_utf8(&decoded).unwrap());
        } else {
            combined.push_str(std::str::from_utf8(stream).unwrap());
        }
        combined.push('\n');
    }
    combined
}

/// Pure-std ZIP local-header inspector returning `(filename, compressed_bytes)` pairs.
fn zip_entries(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 30 <= zip.len() && &zip[pos..pos + 4] == b"PK\x03\x04" {
        let comp_len =
            u32::from_le_bytes([zip[pos + 18], zip[pos + 19], zip[pos + 20], zip[pos + 21]])
                as usize;
        let name_len = u16::from_le_bytes([zip[pos + 26], zip[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([zip[pos + 28], zip[pos + 29]]) as usize;
        let name_start = pos + 30;
        let name = String::from_utf8(zip[name_start..name_start + name_len].to_vec()).unwrap();
        let data_start = name_start + name_len + extra_len;
        let data = zip[data_start..data_start + comp_len].to_vec();
        out.push((name, data));
        pos = data_start + comp_len;
    }
    out
}

#[test]
fn library_overrides_converge_across_html_pdf_epub_and_svg() {
    let doc = parse_markdown(SAMPLE_MD);
    let overrides = [
        "accent=#ff0000",
        "code-bg=#00ff00",
        "quote_bar=#0000ff",
        "bg=#faf5eb",
    ];
    let theme = Theme::default().with_color_overrides(overrides).unwrap();

    // Expected manual ThemeColors mutation for byte-exact cross-check.
    let mut manual_theme = Theme::default();
    manual_theme.colors.accent = "#ff0000".to_string();
    manual_theme.colors.code_bg = "#00ff00".to_string();
    manual_theme.colors.quote_bar = "#0000ff".to_string();
    manual_theme.colors.bg = "#faf5eb".to_string();

    // HTML
    let html = render_html_document(
        &doc,
        &HtmlOptions {
            theme: theme.clone(),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let (light_root, dark_media) = html
        .split_once("@media (prefers-color-scheme: dark)")
        .expect("Auto appearance preserves dark media query");
    assert!(light_root.contains("--fmd-accent: #ff0000;"));
    assert!(light_root.contains("--fmd-code-bg: #00ff00;"));
    assert!(light_root.contains("--fmd-quote-bar: #0000ff;"));
    assert!(light_root.contains("--fmd-bg: #faf5eb;"));
    // Unqualified overrides under Auto must not clobber the dark media query.
    assert!(dark_media.contains("--fmd-bg: #0d1117;"));
    assert!(dark_media.contains("--fmd-accent: #4493f8;"));

    // PDF: pure red link (1 0 0), pure green code bg (0 1 0), pure blue quote bar (0 0 1).
    let pdf = render_pdf_document(
        &doc,
        &PdfOptions {
            theme: theme.clone(),
            metadata_epoch_seconds: Some(1_700_000_000),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let default_pdf = render_pdf_document(
        &doc,
        &PdfOptions {
            metadata_epoch_seconds: Some(1_700_000_000),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert_ne!(pdf, default_pdf);
    let streams = pdf_page_streams(&pdf);
    assert!(
        streams.contains("1 0 0 rg") || streams.contains("1.000 0.000 0.000 rg"),
        "PDF must paint overridden red accent: {streams}"
    );
    assert!(
        streams.contains("0 1 0 rg") || streams.contains("0.000 1.000 0.000 rg"),
        "PDF must paint overridden green code_bg: {streams}"
    );
    assert!(
        streams.contains("0 0 1 RG") || streams.contains("0.000 0.000 1.000 RG"),
        "PDF must stroke overridden blue quote_bar: {streams}"
    );

    // SVG
    let svg_bytes = render_svg(
        &doc,
        &SvgOptions {
            theme: theme.clone(),
            ..SvgOptions::default()
        },
    );
    let svg = String::from_utf8(svg_bytes).unwrap();
    assert!(svg.contains("#ff0000"), "SVG missing overridden accent");
    assert!(svg.contains("#00ff00"), "SVG missing overridden code_bg");
    assert!(svg.contains("#0000ff"), "SVG missing overridden quote_bar");
    assert!(svg.contains("#faf5eb"), "SVG missing overridden bg");

    // EPUB: matches manual theme byte-for-byte and updates OEBPS/style.css relative to default.
    let epub = render_epub(
        &doc,
        &HtmlOptions {
            theme,
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let manual_epub = render_epub(
        &doc,
        &HtmlOptions {
            theme: manual_theme,
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let default_epub = render_epub(&doc, &HtmlOptions::default()).unwrap();
    assert_eq!(epub, manual_epub);
    assert_ne!(epub, default_epub);
    let override_css = zip_entries(&epub)
        .into_iter()
        .find(|(name, _)| name == "OEBPS/style.css")
        .unwrap()
        .1;
    let default_css = zip_entries(&default_epub)
        .into_iter()
        .find(|(name, _)| name == "OEBPS/style.css")
        .unwrap()
        .1;
    assert_ne!(override_css, default_css);
}

#[test]
fn library_dark_and_scoped_auto_overrides_converge() {
    let doc = parse_markdown(SAMPLE_MD);

    // Explicit Dark appearance: unqualified override targets active dark palette.
    let dark_theme = Theme::for_appearance(SystemAppearance::Dark)
        .with_color_overrides(["accent=#ff00ff", "bg=#101018"])
        .unwrap();
    let dark_html = render_html_document(
        &doc,
        &HtmlOptions {
            theme: dark_theme.clone(),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert!(dark_html.contains("--fmd-accent: #ff00ff;"));
    assert!(dark_html.contains("--fmd-bg: #101018;"));
    assert!(!dark_html.contains("@media (prefers-color-scheme: dark)"));

    let dark_svg = String::from_utf8(render_svg(
        &doc,
        &SvgOptions {
            theme: dark_theme.clone(),
            ..SvgOptions::default()
        },
    ))
    .unwrap();
    assert!(dark_svg.contains("#ff00ff"));
    assert!(dark_svg.contains("#101018"));

    let dark_pdf = render_pdf_document(
        &doc,
        &PdfOptions {
            theme: dark_theme,
            metadata_epoch_seconds: Some(1_700_000_000),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let dark_streams = pdf_page_streams(&dark_pdf);
    assert!(
        dark_streams.contains("1 0 1 rg") || dark_streams.contains("1.000 0.000 1.000 rg"),
        "dark PDF must paint overridden magenta accent: {dark_streams}"
    );

    // Auto appearance with explicit `dark:` and `both:` prefixes.
    let auto_scoped = Theme::default()
        .with_color_overrides(["both:accent=#7c3aed", "dark:bg=#090b10"])
        .unwrap();
    let auto_html = render_html_document(
        &doc,
        &HtmlOptions {
            theme: auto_scoped,
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let (light_part, dark_part) = auto_html
        .split_once("@media (prefers-color-scheme: dark)")
        .unwrap();
    assert!(light_part.contains("--fmd-accent: #7c3aed;"));
    assert!(light_part.contains("--fmd-bg: #ffffff;"));
    assert!(dark_part.contains("--fmd-accent: #7c3aed;"));
    assert!(dark_part.contains("--fmd-bg: #090b10;"));
}

#[test]
fn empty_overrides_produce_bit_identical_outputs() {
    let doc = parse_markdown(SAMPLE_MD);
    let empty_theme = Theme::default()
        .with_color_overrides(std::iter::empty::<&str>())
        .unwrap();
    assert_eq!(empty_theme, Theme::default());

    let html_default = render_html_document(&doc, &HtmlOptions::default()).unwrap();
    let html_empty = render_html_document(
        &doc,
        &HtmlOptions {
            theme: empty_theme.clone(),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert_eq!(html_default, html_empty);

    let pdf_default = render_pdf_document(
        &doc,
        &PdfOptions {
            metadata_epoch_seconds: Some(1_700_000_000),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let pdf_empty = render_pdf_document(
        &doc,
        &PdfOptions {
            theme: empty_theme.clone(),
            metadata_epoch_seconds: Some(1_700_000_000),
            ..PdfOptions::default()
        },
    )
    .unwrap();
    assert_eq!(pdf_default, pdf_empty);

    let epub_default = render_epub(&doc, &HtmlOptions::default()).unwrap();
    let epub_empty = render_epub(
        &doc,
        &HtmlOptions {
            theme: empty_theme.clone(),
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    assert_eq!(epub_default, epub_empty);

    let svg_default = render_svg(&doc, &SvgOptions::default());
    let svg_empty = render_svg(
        &doc,
        &SvgOptions {
            theme: empty_theme,
            ..SvgOptions::default()
        },
    );
    assert_eq!(svg_default, svg_empty);
}

#[cfg(feature = "cli")]
mod cli_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Output};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fmd-theme-color-{label}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_fmd(args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fmd"));
        cmd.args(args);
        cmd.env("SOURCE_DATE_EPOCH", "1700000000");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    }

    #[test]
    fn cli_render_overrides_all_four_formats_and_repeats_last_wins() {
        let dir = temp_dir("render-all");
        let input = dir.join("doc.md");
        fs::write(&input, SAMPLE_MD).unwrap();
        let input_s = input.to_str().unwrap();

        // Bit-identical baseline when --theme-color is omitted.
        let base_html = run_fmd(&["--no-config", input_s], &[]);
        assert!(base_html.status.success());
        let expected_base_html =
            render_html_document(&parse_markdown(SAMPLE_MD), &HtmlOptions::default()).unwrap();
        assert_eq!(
            String::from_utf8(base_html.stdout).unwrap(),
            expected_base_html
        );

        let base_pdf_path = dir.join("base.pdf");
        let base_pdf = run_fmd(
            &[
                "--no-config",
                input_s,
                "--to",
                "pdf",
                "--out",
                base_pdf_path.to_str().unwrap(),
            ],
            &[],
        );
        assert!(base_pdf.status.success());
        let expected_base_pdf = render_pdf_document(
            &parse_markdown(SAMPLE_MD),
            &PdfOptions {
                metadata_epoch_seconds: Some(1_700_000_000),
                ..PdfOptions::default()
            },
        )
        .unwrap();
        assert_eq!(fs::read(&base_pdf_path).unwrap(), expected_base_pdf);

        // Repeated flags: last accent (#ff0000) wins over earlier #112233.
        let flags = [
            "--no-config",
            input_s,
            "--theme-color",
            "accent=#112233",
            "--theme-color",
            "accent=#ff0000",
            "--theme-color",
            "code-bg=#00ff00",
            "--theme-color",
            "dark:accent=#c084fc",
        ];

        // HTML
        let html_out = run_fmd(&flags, &[]);
        assert!(
            html_out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&html_out.stderr)
        );
        let html = String::from_utf8(html_out.stdout).unwrap();
        let (light_root, dark_media) = html
            .split_once("@media (prefers-color-scheme: dark)")
            .unwrap();
        assert!(light_root.contains("--fmd-accent: #ff0000;"));
        assert!(!light_root.contains("--fmd-accent: #112233;"));
        assert!(light_root.contains("--fmd-code-bg: #00ff00;"));
        assert!(dark_media.contains("--fmd-accent: #c084fc;"));

        // PDF
        let pdf_path = dir.join("themed.pdf");
        let mut pdf_args = flags.to_vec();
        pdf_args.extend(["--to", "pdf", "--out", pdf_path.to_str().unwrap()]);
        let pdf_out = run_fmd(&pdf_args, &[]);
        assert!(
            pdf_out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&pdf_out.stderr)
        );
        let pdf_bytes = fs::read(&pdf_path).unwrap();
        assert_ne!(pdf_bytes, expected_base_pdf);
        let streams = pdf_page_streams(&pdf_bytes);
        assert!(streams.contains("1 0 0 rg") || streams.contains("1.000 0.000 0.000 rg"));
        assert!(streams.contains("0 1 0 rg") || streams.contains("0.000 1.000 0.000 rg"));

        // SVG
        let mut svg_args = flags.to_vec();
        svg_args.extend(["--to", "svg"]);
        let svg_out = run_fmd(&svg_args, &[]);
        assert!(svg_out.status.success());
        let svg = String::from_utf8(svg_out.stdout).unwrap();
        assert!(svg.contains("#ff0000"));
        assert!(svg.contains("#00ff00"));

        // EPUB
        let epub_path = dir.join("themed.epub");
        let mut epub_args = flags.to_vec();
        epub_args.extend(["--to", "epub", "--out", epub_path.to_str().unwrap()]);
        let epub_out = run_fmd(&epub_args, &[]);
        assert!(epub_out.status.success());
        let expected_theme = Theme::default()
            .with_color_overrides(["accent=#ff0000", "code-bg=#00ff00", "dark:accent=#c084fc"])
            .unwrap();
        let expected_epub = render_epub(
            &parse_markdown(SAMPLE_MD),
            &HtmlOptions {
                theme: expected_theme,
                ..HtmlOptions::default()
            },
        )
        .unwrap();
        assert_eq!(fs::read(&epub_path).unwrap(), expected_epub);
    }

    #[test]
    fn cli_overrides_layer_over_config_theme_colors() {
        let dir = temp_dir("config-layer");
        let cfg_path = dir.join("fmd.conf");
        fs::write(
            &cfg_path,
            "[theme.colors]\naccent = \"#114488\"\ncode-bg = #eef2ff\n[theme.colors.dark]\nbg = #10141c\n",
        )
        .unwrap();
        let input = dir.join("doc.md");
        fs::write(&input, SAMPLE_MD).unwrap();
        let envs = [("FMD_CONFIG", cfg_path.to_str().unwrap())];

        // Config alone applies to HTML.
        let from_cfg = run_fmd(&[input.to_str().unwrap()], &envs);
        assert!(from_cfg.status.success());
        let html_cfg = String::from_utf8(from_cfg.stdout).unwrap();
        assert!(html_cfg.contains("--fmd-accent: #114488;"));
        assert!(html_cfg.contains("--fmd-code-bg: #eef2ff;"));
        assert!(html_cfg.contains("--fmd-bg: #10141c;"));

        // CLI --theme-color overrides accent while keeping config's code_bg and dark:bg.
        let layered = run_fmd(
            &[input.to_str().unwrap(), "--theme-color", "accent=#ff0000"],
            &envs,
        );
        assert!(layered.status.success());
        let html_layered = String::from_utf8(layered.stdout).unwrap();
        assert!(html_layered.contains("--fmd-accent: #ff0000;"));
        assert!(!html_layered.contains("--fmd-accent: #114488;"));
        assert!(html_layered.contains("--fmd-code-bg: #eef2ff;"));
        assert!(html_layered.contains("--fmd-bg: #10141c;"));
    }

    #[test]
    fn cli_book_applies_theme_color_across_all_outputs_and_rejects_check_links_conflict() {
        let dir = temp_dir("book");
        let book_dir = dir.join("src");
        let out_dir = dir.join("dist");
        fs::create_dir_all(&book_dir).unwrap();
        fs::write(book_dir.join("01-intro.md"), SAMPLE_MD).unwrap();

        let out = run_fmd(
            &[
                "--no-config",
                "book",
                book_dir.to_str().unwrap(),
                "--to",
                "all",
                "--out-dir",
                out_dir.to_str().unwrap(),
                "--theme-color",
                "accent=#ff0000",
                "--theme-color",
                "code-bg=#00ff00",
            ],
            &[],
        );
        assert!(
            out.status.success(),
            "book stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let chapter_html = fs::read_to_string(out_dir.join("01-intro.html")).unwrap();
        assert!(chapter_html.contains("--fmd-accent: #ff0000;"));
        assert!(chapter_html.contains("--fmd-code-bg: #00ff00;"));

        let pdf_bytes = fs::read(out_dir.join("src.pdf")).unwrap();
        let streams = pdf_page_streams(&pdf_bytes);
        assert!(streams.contains("1 0 0 rg") || streams.contains("1.000 0.000 0.000 rg"));

        let epub_bytes = fs::read(out_dir.join("src.epub")).unwrap();
        assert!(
            zip_entries(&epub_bytes)
                .iter()
                .any(|(name, _)| name == "OEBPS/style.css")
        );

        // `--check-links` conflicts with `--theme-color` -> exit 64.
        let conflict = run_fmd(
            &[
                "--no-config",
                "book",
                book_dir.to_str().unwrap(),
                "--check-links",
                "--theme-color",
                "accent=#ff0000",
            ],
            &[],
        );
        assert_eq!(conflict.status.code(), Some(64));
    }

    #[test]
    fn cli_invalid_theme_color_exits_64_with_clear_diagnostics() {
        let dir = temp_dir("invalid");
        let input = dir.join("doc.md");
        let out_file = dir.join("out.html");
        fs::write(&input, SAMPLE_MD).unwrap();
        let input_s = input.to_str().unwrap();

        for bad in [
            "bogus=#ff0000",
            "accent=ff0000",
            "accent=#f0af",
            "accent=#ff00aacc",
            "accent=#gggggg",
            "accent",
            "neon:accent=#ff0000",
        ] {
            let res = run_fmd(
                &["--no-config", "--json", input_s, "--theme-color", bad],
                &[],
            );
            assert_eq!(
                res.status.code(),
                Some(64),
                "expected exit 64 for {bad:?}, stderr: {}",
                String::from_utf8_lossy(&res.stderr)
            );
            let stderr = String::from_utf8_lossy(&res.stderr);
            assert!(
                stderr.contains("\"code\":\"usage_error\""),
                "expected usage_error JSON for {bad:?}, got: {stderr}"
            );
        }

        // `fmd watch` also fails fast with exit 64 before starting a watch loop.
        let watch_bad = run_fmd(
            &[
                "--no-config",
                "watch",
                input_s,
                "--out",
                out_file.to_str().unwrap(),
                "--theme-color",
                "accent=#12345678",
            ],
            &[],
        );
        assert_eq!(watch_bad.status.code(), Some(64));
        assert!(
            String::from_utf8_lossy(&watch_bad.stderr).contains("#RRGGBB"),
            "watch stderr: {}",
            String::from_utf8_lossy(&watch_bad.stderr)
        );
    }
}
