//! End-to-end smoke test for the HTML render path. Tests may use `unwrap` for
//! brevity, so opt out of the crate-wide restriction lints here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::Path;

use franken_markdown::{HtmlOptions, PdfImageAsset, Theme, render_html};

fn render(md: &str) -> String {
    render_html(md, &HtmlOptions::default()).unwrap()
}

fn main_inner(html: &str) -> &str {
    let start_marker = "<main class=\"fmd\">\n";
    let end_marker = "</main>\n</body>";
    let start = html.find(start_marker).unwrap() + start_marker.len();
    let end = html.find(end_marker).unwrap();
    &html[start..end]
}

#[test]
fn renders_core_constructs() {
    let md = "\
# Title

A **bold** and *italic* and `code` paragraph with a [link](https://example.com).

- one
- two
- [x] done

1. first
2. second

> a quote

```rust
fn main() {}
```

| A | B |
|---|---|
| 1 | 2 |

---
";
    let html = render(md);

    // Document scaffolding + self-contained styling.
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<style>"));
    assert!(html.contains("<title>Title</title>"));

    // Blocks.
    assert!(html.contains("<h1 id=\"title\">Title</h1>"));
    assert!(html.contains("<strong>bold</strong>"));
    assert!(html.contains("<em>italic</em>"));
    assert!(html.contains("<code>code</code>"));
    assert!(html.contains("<a href=\"https://example.com\">link</a>"));
    assert!(html.contains("<ul>"));
    assert!(html.contains("<li>one</li>"));
    assert!(html.contains("type=\"checkbox\" disabled checked"));
    assert!(html.contains("<ol>"));
    assert!(html.contains("<blockquote>"));
    assert!(html.contains("<pre><code class=\"language-rust\">"));
    assert!(
        html.contains(
            "<div class=\"table-wrap\" role=\"region\" aria-label=\"Markdown table\" tabindex=\"0\">\n<table>"
        )
    );
    assert!(html.contains("<th>A</th>"));
    assert!(html.contains("<td>1</td>"));
    assert!(html.contains("<hr>"));
}

#[test]
fn default_html_includes_responsive_table_and_print_css() {
    let html = render("| A | B |\n|---|---|\n| one | two |");

    assert!(
        html.contains(
            "<div class=\"table-wrap\" role=\"region\" aria-label=\"Markdown table\" tabindex=\"0\">\n<table>"
        )
    );
    assert!(html.contains(".table-wrap {\n  margin: 0 0 1.4em;\n  overflow-x: auto;"));
    assert!(html.contains(".table-wrap:focus-visible {"));
    assert!(html.contains("outline-offset: 3px;"));
    assert!(html.contains("break-inside: avoid;"));
    assert!(html.contains("@media print {"));
    assert!(html.contains(".table-wrap {\n    overflow: visible;"));
    assert!(html.contains("letter-spacing: 0;"));
    assert!(!html.contains("letter-spacing: -"));
}

#[test]
fn approved_html_preview_snapshot_matches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/html");
    let source = fs::read_to_string(root.join("preview.md")).unwrap();
    let expected = fs::read_to_string(root.join("preview.article.html")).unwrap();
    let actual = render(&source);

    assert_eq!(expected.trim_end(), main_inner(&actual).trim_end());
}

#[test]
fn html_escaping_is_safe() {
    let html = render("A <script>alert(1)</script> & a < b");
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains("&lt;script&gt;"));
    assert!(html.contains("&amp;"));
}

#[test]
fn host_supplied_svg_image_assets_render_as_self_contained_data_uris() {
    let opts = HtmlOptions {
        image_assets: vec![PdfImageAsset::new(
            "diagrams/flow.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><text>Flow</text></svg>"#
                .to_vec(),
        )],
        ..HtmlOptions::default()
    };
    let html = render_html(
        "![Flow chart](diagrams/flow.svg \"Rendered diagram\")",
        &opts,
    )
    .unwrap();

    assert!(html.contains("<img src=\"data:image/svg+xml;base64,"));
    assert!(html.contains("alt=\"Flow chart\""));
    assert!(html.contains("title=\"Rendered diagram\""));
    assert!(!html.contains("src=\"diagrams/flow.svg\""));
}

#[test]
fn host_supplied_image_assets_do_not_bypass_unsafe_image_destinations() {
    let opts = HtmlOptions {
        image_assets: vec![PdfImageAsset::new(
            "data:text/html;base64,PHN2Zy8+",
            b"<svg/>".to_vec(),
        )],
        ..HtmlOptions::default()
    };
    let html = render_html("![Unsafe](data:text/html;base64,PHN2Zy8+)", &opts).unwrap();

    assert!(html.contains("<p>Unsafe</p>"));
    assert!(!html.contains("<img"));
    assert!(!html.contains("data:image"));
}

#[test]
fn heading_ids_are_unique_non_empty_and_collision_safe() {
    let html = render("# Alpha\n\n# Alpha\n\n# Alpha 2\n\n# Alpha\n\n# !!!\n\n# ???");

    assert!(html.contains("<h1 id=\"alpha\">Alpha</h1>"));
    // The second "Alpha" also carries GitHub's name for it, alpha-1, as a
    // named anchor; the third gets none because alpha-2 is already an id.
    assert!(
        html.contains("<h1 id=\"alpha-2\"><a name=\"alpha-1\" aria-hidden=\"true\"></a>Alpha</h1>")
    );
    assert!(html.contains("<h1 id=\"alpha-2-2\">Alpha 2</h1>"));
    assert!(html.contains("<h1 id=\"alpha-3\">Alpha</h1>"));
    assert!(html.contains("<h1 id=\"section\">!!!</h1>"));
    assert!(html.contains("<h1 id=\"section-2\">???</h1>"));
    assert!(!html.contains("id=\"\""));
}

#[test]
fn heading_plain_text_projection_preserves_raw_html_source() {
    // Safe-subset tags stay sanitized markup; the title and slug use text.
    let html = render("# Title <i>raw</i>");
    assert!(html.contains("<title>Title raw</title>"), "{html}");
    assert!(
        html.contains("<h1 id=\"title-raw\">Title <i>raw</i></h1>"),
        "{html}"
    );

    // Tags outside the subset keep their visible source in title and slug.
    let html = render("# Title <blink>raw</blink>");
    assert!(html.contains("<title>Title &lt;blink&gt;raw&lt;/blink&gt;</title>"));
    assert!(
        html.contains("<h1 id=\"title-blinkrawblink\">Title &lt;blink&gt;raw&lt;/blink&gt;</h1>")
    );
}

#[test]
fn unsafe_markdown_url_schemes_are_neutralized() {
    let html = render(
        "[bad](javascript:alert(1)) \
         [bad_case](JaVaScRiPt:alert(3)) \
         [obfuscated](<java\tscript:alert(2)>) \
         ![image alt](data:text/html;base64,PHN2Zy8+) \
         ![bad mail image](mailto:pic@example.com) \
         [web](https://example.com?q=1) \
         [web_upper](HTTPS://EXAMPLE.com/Path) \
         [mail](mailto:hello@example.com) \
         [mail_upper](MAILTO:hello@example.com) \
         [phone](tel:+15551234567) \
         [phone_upper](TEL:+15550000000) \
         [anchor](#section) \
         [relative](docs/page.md) \
         [network](//example.com/image.png) \
         ![remote](https://example.com/image.png) \
         ![remote_upper](HTTP://example.com/image.png)",
    );

    assert!(!html.contains("javascript:"));
    assert!(!html.contains("JaVaScRiPt:"));
    assert!(!html.contains("java\tscript:"));
    assert!(!html.contains("data:image"));
    assert!(!html.contains("<img src=\"mailto:"));
    assert!(!html.contains("<a href=\"javascript"));
    assert!(!html.contains("<img src=\"data:"));
    assert!(html.contains("bad"));
    assert!(html.contains("bad_case"));
    assert!(html.contains("obfuscated"));
    assert!(html.contains("image alt"));
    assert!(html.contains("bad mail image"));
    assert!(html.contains("<a href=\"https://example.com?q=1\">web</a>"));
    assert!(html.contains("<a href=\"HTTPS://EXAMPLE.com/Path\">web_upper</a>"));
    assert!(html.contains("<a href=\"mailto:hello@example.com\">mail</a>"));
    assert!(html.contains("<a href=\"MAILTO:hello@example.com\">mail_upper</a>"));
    assert!(html.contains("<a href=\"tel:+15551234567\">phone</a>"));
    assert!(html.contains("<a href=\"TEL:+15550000000\">phone_upper</a>"));
    assert!(html.contains("<a href=\"#section\">anchor</a>"));
    assert!(html.contains("<a href=\"docs/page.md\">relative</a>"));
    assert!(html.contains("<a href=\"//example.com/image.png\">network</a>"));
    assert!(html.contains("<img src=\"https://example.com/image.png\" alt=\"remote\">"));
    assert!(html.contains("<img src=\"HTTP://example.com/image.png\" alt=\"remote_upper\">"));
}

#[test]
fn empty_image_destinations_render_alt_text_without_empty_src() {
    let html = render("![fallback alt]()");

    assert!(!html.contains("<img"));
    assert!(!html.contains("src=\"\""));
    assert!(html.contains("fallback alt"));
}

#[test]
fn serif_theme_changes_font_stack() {
    let opts = HtmlOptions {
        theme: Theme::serif(),
        ..HtmlOptions::default()
    };
    let html = render_html("# Hi", &opts).unwrap();
    assert!(html.contains("serif"));
    assert!(html.contains("Source Serif"));
}

#[test]
fn default_html_embeds_deterministic_subset_font_faces() {
    let md = "\
# Font Proof

Body **bold** *italic* ***both*** and `mono`.

```rust
fn main() { println!(\"hello\"); }
```
";
    let first = render(md);
    let second = render(md);

    assert_eq!(first, second, "embedded font CSS must be deterministic");
    assert!(first.contains("@font-face {"));
    assert!(first.contains("font-family: \"FMD Body\";"));
    assert!(first.contains("font-family: \"FMD Mono\";"));
    assert!(first.contains("font-style: italic;"));
    assert!(first.contains("font-weight: 700;"));
    // WOFF1 is the default embed format (ge1t): subsets are wrapped in the
    // renderer's own deterministic DEFLATE container.
    assert!(first.contains("data:font/woff;base64,"));
    assert!(first.contains("--fmd-font-body: \"FMD Body\","));
    assert!(first.contains("--fmd-font-mono: \"FMD Mono\","));
    assert!(
        first.matches("data:font/woff;base64,").count() >= 5,
        "expected regular/bold/italic/bold-italic body faces plus mono"
    );
    assert!(
        first.len() < 500_000,
        "subset fonts should keep small documents comfortably below 500KB"
    );
}

#[test]
fn custom_stylesheet_replaces_default() {
    let opts = HtmlOptions {
        custom_css: Some("body{color:red}".to_string()),
        ..HtmlOptions::default()
    };
    let html = render_html("# Hi", &opts).unwrap();
    assert!(html.contains("body{color:red}"));
    assert!(!html.contains("--fmd-accent"));
    assert!(!html.contains("@font-face"));
}

#[test]
fn pdf_path_returns_valid_mvp_pdf_bytes() {
    use franken_markdown::{PdfOptions, render_pdf};
    let pdf = render_pdf("# Hi", &PdfOptions::default()).unwrap();
    assert!(pdf.starts_with(b"%PDF-1.7\n"));
    assert!(pdf.ends_with(b"%%EOF\n"));
    assert!(
        pdf.windows(b"/Type /Catalog".len())
            .any(|w| w == b"/Type /Catalog")
    );
    assert!(pdf.len() > 500);
}
