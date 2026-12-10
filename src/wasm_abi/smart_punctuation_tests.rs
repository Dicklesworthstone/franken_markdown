//! Real source-aware browser binding parity and source-coordinate regressions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn source() -> String {
    r#"# "Title" -- café

"Before *middle* after" ... It's here.

Literal \"escaped\" &quot;entity&quot; &#45;&#45; and `"code" -- ...`.

["label"](https://example.com/a--b "title --")

Term
: "definition" --

```text
"literal fence" -- ...
"#
    .replace('\n', "\r\n")
}

fn html(source: &str, smart: bool, profile: Option<&str>) -> FmdRenderResult {
    render_html_configured_source(
        source,                     // markdown
        None,                       // font
        None,                       // dark_mode
        None,                       // title
        None,                       // custom_css
        false,                      // allow_raw_html
        None,                       // font_scale
        Vec::new(),                 // body_regular
        Vec::new(),                 // body_bold
        Vec::new(),                 // body_italic
        Vec::new(),                 // body_bold_italic
        Vec::new(),                 // mono_regular
        Vec::new(),                 // font_weights
        Vec::new(),                 // image_destinations
        Vec::new(),                 // image_bytes_flat
        Vec::new(),                 // image_bytes_lengths
        None,                       // lang
        false,                      // toc
        None,                       // toc_depth
        None,                       // html_font_format
        None,                       // font_embedding
        profile.map(str::to_owned), // authoring_profile
        None,                       // author
        None,                       // appearance
        smart,                      // smart_punctuation
    )
    .unwrap()
}

fn epub(source: &str, smart: bool, profile: Option<&str>) -> FmdRenderResult {
    render_epub_configured_source(
        source,                     // markdown
        None,                       // font
        None,                       // dark_mode
        None,                       // title
        None,                       // lang
        None,                       // font_scale
        None,                       // custom_css
        false,                      // toc
        None,                       // toc_depth
        Vec::new(),                 // image_destinations
        Vec::new(),                 // image_bytes_flat
        Vec::new(),                 // image_bytes_lengths
        Vec::new(),                 // body_regular
        Vec::new(),                 // body_bold
        Vec::new(),                 // body_italic
        Vec::new(),                 // body_bold_italic
        Vec::new(),                 // mono_regular
        Vec::new(),                 // font_weights
        None,                       // font_embedding
        profile.map(str::to_owned), // authoring_profile
        None,                       // author
        None,                       // appearance
        smart,                      // smart_punctuation
    )
    .unwrap()
}

fn svg(source: &str, smart: bool, profile: Option<&str>) -> FmdRenderResult {
    render_svg_configured_source(
        source,                     // markdown
        None,                       // font
        None,                       // dark_mode
        None,                       // font_scale
        None,                       // max_width_pt
        Vec::new(),                 // image_destinations
        Vec::new(),                 // image_bytes_flat
        Vec::new(),                 // image_bytes_lengths
        Vec::new(),                 // body_regular
        Vec::new(),                 // body_bold
        Vec::new(),                 // body_italic
        Vec::new(),                 // body_bold_italic
        Vec::new(),                 // mono_regular
        Vec::new(),                 // font_weights
        profile.map(str::to_owned), // authoring_profile
        false,                      // toc
        None,                       // toc_depth
        None,                       // appearance
        smart,                      // smart_punctuation
    )
    .unwrap()
}

fn pdf(source: &str, smart: bool, profile: Option<&str>, archival: bool) -> FmdRenderResult {
    render_pdf_configured_source(
        source,                              // markdown
        None,                                // font
        None,                                // dark_mode
        None,                                // title
        None,                                // author
        None,                                // metadata_epoch_seconds
        false,                               // allow_raw_html
        false,                               // code_line_numbers
        Vec::new(),                          // image_destinations
        Vec::new(),                          // image_bytes_flat
        Vec::new(),                          // image_bytes_lengths
        Vec::new(),                          // body_regular
        Vec::new(),                          // body_bold
        Vec::new(),                          // body_italic
        Vec::new(),                          // body_bold_italic
        Vec::new(),                          // mono_regular
        Vec::new(),                          // font_weights
        None,                                // base_font_size
        None,                                // heading_scale
        None,                                // table_font_size
        false,                               // page_numbers
        None,                                // font_scale
        None,                                // lang
        false,                               // toc
        None,                                // toc_depth
        None,                                // fit_to_pages
        false,                               // microtype_protrusion
        Vec::new(),                          // page_geometry
        Vec::new(),                          // running_slots
        false,                               // header_rule
        false,                               // footer_rule
        false,                               // skip_first_page
        Vec::new(),                          // running_image_destinations
        Vec::new(),                          // running_image_positions
        Vec::new(),                          // running_image_heights
        None,                                // typography
        if archival { "2b" } else { "off" }, // profile
        archival,                            // strict
        None,                                // baseline_grid_pt
        profile.map(str::to_owned),          // authoring_profile
        None,                                // appearance
        smart,                               // smart_punctuation
    )
    .unwrap()
}

#[test]
fn source_bindings_match_native_renderers_for_every_authoring_profile() {
    let source = source();
    for profile in [None, Some("commonmark-gfm"), Some("gfm-plus")] {
        let dialect = parse_authoring_profile(profile).unwrap();
        let options = WasmRenderOptions {
            profile: dialect,
            ..WasmRenderOptions::default()
        };
        let doc = crate::parse::parse_with_smart_punctuation(&source, dialect);
        let expected_html = crate::render_html_document(&doc, &options.html_options()).unwrap();
        let output = html(&source, true, profile);
        assert_eq!(output.bytes(), expected_html.as_bytes(), "HTML {profile:?}");
        assert!(expected_html.contains("“Title” – café"));
        assert!(expected_html.contains("“Before <em>middle</em> after” … It’s here."));
        assert!(expected_html.contains(r#""escaped" "entity" --"#));
        assert!(expected_html.contains("https://example.com/a--b"));
        assert!(expected_html.contains("title=\"title --\""));
        assert!(expected_html.contains(r#""code" -- ..."#));
        assert_eq!(
            pdf(&source, true, profile, false).bytes(),
            crate::render_pdf_document(&doc, &options.pdf_options()).unwrap(),
            "PDF {profile:?}",
        );
        assert_eq!(
            epub(&source, true, profile).bytes(),
            crate::render_epub(&doc, &options.html_options()).unwrap(),
            "EPUB {profile:?}",
        );
        let doc = crate::apply_profile(&doc, dialect);
        assert_eq!(
            svg(&source, true, profile).bytes(),
            crate::render_svg(&doc, &crate::SvgOptions::default()),
            "SVG {profile:?}",
        );
    }
}

#[test]
fn disabled_source_bindings_preserve_the_existing_output_bytes() {
    let source = source();
    let options = WasmRenderOptions::default();
    let doc = crate::parse_markdown(&source);
    assert_eq!(
        html(&source, false, None).bytes(),
        wasm::render_html(&source, &options).unwrap().bytes
    );
    assert_eq!(
        pdf(&source, false, None, false).bytes(),
        wasm::render_pdf(&source, &options).unwrap().bytes
    );
    assert_eq!(
        epub(&source, false, None).bytes(),
        crate::render_epub(&doc, &options.html_options()).unwrap()
    );
    assert_eq!(
        svg(&source, false, None).bytes(),
        crate::render_svg(&doc, &crate::SvgOptions::default())
    );
    assert_ne!(
        html(&source, false, None).bytes(),
        html(&source, true, None).bytes()
    );
    assert_ne!(
        pdf(&source, false, None, false).bytes(),
        pdf(&source, true, None, false).bytes()
    );
    assert_ne!(
        epub(&source, false, None).bytes(),
        epub(&source, true, None).bytes()
    );
    assert_ne!(
        svg(&source, false, None).bytes(),
        svg(&source, true, None).bytes()
    );
}

#[test]
fn source_punctuation_preserves_original_utf8_crlf_diagnostic_coordinates() {
    let source = source();
    let start = source.find("```text").unwrap();
    let span = format!("\"start\":{start},\"end\":{}", source.len());
    for output in [
        html(&source, true, None),
        pdf(&source, true, None, false),
        epub(&source, true, None),
        svg(&source, true, None),
    ] {
        assert_eq!(output.source_length(), source.len());
        let diagnostics = output.diagnostics_json();
        assert!(
            diagnostics.contains("\"code\":\"unclosed_fence\""),
            "{diagnostics}"
        );
        assert!(diagnostics.contains(&span), "{diagnostics}");
    }
}

#[test]
fn source_punctuation_composes_with_strict_archival_pdf() {
    let source = source();
    let doc =
        crate::parse::parse_with_smart_punctuation(&source, Some(crate::Profile::CommonMarkGfm));
    let options = WasmRenderOptions {
        profile: Some(crate::Profile::CommonMarkGfm),
        ..WasmRenderOptions::default()
    };
    let output = pdf(&source, true, Some("commonmark-gfm"), true);
    let expected = crate::render_pdf_document_pdfa(
        &doc,
        &options.pdf_options(),
        crate::PdfASettings::a2b_strict(),
    )
    .unwrap();
    assert_eq!(output.bytes(), expected);
    assert_eq!(output.source_length(), source.len());
    assert!(
        output
            .diagnostics_json()
            .contains("\"code\":\"unclosed_fence\"")
    );
}
