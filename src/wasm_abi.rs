//! `wasm-bindgen` adapter for the browser package.
//!
//! This module is intentionally feature-gated behind `wasm-bindgen`. The core
//! `crate::wasm` API remains dependency-free and is the source of truth; this
//! file only maps that API into a JavaScript-callable shape without hand-written
//! unsafe pointer exports.
//!
//! Book and workspace exports require `wasm-book` and `wasm-workspace`.
//! Their ordinary Rust functions remain available; only the JavaScript export
//! roots are conditional, so render-only cdylibs need not retain those callers.

use wasm_bindgen::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use crate::wasm::{self, WasmRenderOptions};
use crate::{
    BookInput, DarkModePolicy, FontAssetSlot, Theme, ZipWriter, book_pdf_document, build_book,
    build_search_index, compute_diff, compute_doc_stats, inject_book_nav, parse_markdown,
    render_epub, render_html_document, render_interactive_html_checked, rewrite_links_for_site,
    search_index_json,
};

mod pdf_page;
pub use pdf_page::{
    render_book_pdf_configured_advanced, render_book_pdf_configured_grid,
    render_book_pdf_configured_page, render_book_pdf_configured_profiled,
    render_book_pdf_configured_source_options, render_book_pdf_configured_sources,
    render_pdf_configured_appearance, render_pdf_configured_grid, render_pdf_configured_page,
    render_pdf_configured_profiled, render_pdf_configured_source, verify_pdf_configured,
    verify_pdf_configured_appearance, verify_pdf_configured_source,
};

mod epub;
pub use epub::{
    render_epub_configured_advanced, render_epub_configured_appearance,
    render_epub_configured_metadata, render_epub_configured_profiled,
    render_epub_configured_source,
};

#[cfg(test)]
mod font_embedding_tests;

#[cfg(test)]
mod authoring_profile_tests;

#[cfg(test)]
mod interactive_profile_tests;

#[cfg(test)]
mod interactive_appearance_tests;

#[cfg(test)]
mod appearance_tests;

#[cfg(test)]
mod smart_punctuation_tests;

mod analysis_profiles;
pub use analysis_profiles::{
    render_semantic_diff_html_profiled, search_index_full, search_index_profiled,
    semantic_diff_profiled,
};

mod svg;
pub use svg::{
    render_svg_configured_appearance, render_svg_configured_navigation,
    render_svg_configured_profiled, render_svg_configured_resources, render_svg_configured_source,
};

mod font_collection;
pub use font_collection::{extract_font_collection_face, font_collection_face_count};

/// Keep authoring-profile admission separate from the archival PDF profile.
/// In particular, omission preserves the historical extension-enabled default;
/// it is not the same as explicitly selecting CommonMark/GFM.
pub(crate) fn parse_authoring_profile(
    value: Option<&str>,
) -> Result<Option<crate::Profile>, &'static str> {
    match value {
        None => Ok(None),
        Some("commonmark-gfm") => Ok(Some(crate::Profile::CommonMarkGfm)),
        Some("gfm-plus") => Ok(Some(crate::Profile::GfmPlus)),
        Some(_) => Err("profile must be commonmark-gfm or gfm-plus"),
    }
}

/// Preserve the difference between an omitted selector and an explicit preset.
/// No host preferences, environment variables or system colours are consulted.
pub(crate) fn parse_appearance(
    value: Option<&str>,
) -> Result<Option<crate::SystemAppearance>, &'static str> {
    value.map(str::parse).transpose()
}

/// Select the native built-in palettes without resetting independent geometry,
/// font, spacing, code or legacy dark-mode settings. In particular, selecting
/// `auto` after a fixed preset must restore both default palettes.
pub(crate) fn apply_appearance(
    options: &mut WasmRenderOptions,
    appearance: Option<crate::SystemAppearance>,
) {
    if let Some(appearance) = appearance {
        let preset = Theme::for_appearance(appearance);
        options.theme.appearance = preset.appearance;
        options.theme.colors = preset.colors;
        options.theme.dark_colors = preset.dark_colors;
    }
}

/// Render output object exposed to JavaScript.
#[wasm_bindgen]
pub struct FmdRenderResult {
    bytes: Vec<u8>,
    diagnostics_json: String,
    extension: String,
    format: String,
    mime_type: String,
    source_len: usize,
}

#[wasm_bindgen]
impl FmdRenderResult {
    /// Stable output format (`html`, `pdf`, `svg`, `epub`, `zip`, or `diff-html`).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn format(&self) -> String {
        self.format.clone()
    }

    /// Browser MIME type for Blob construction.
    #[wasm_bindgen(getter, js_name = mimeType)]
    #[must_use]
    pub fn mime_type(&self) -> String {
        self.mime_type.clone()
    }

    /// Default file extension without a leading dot.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn extension(&self) -> String {
        self.extension.clone()
    }

    /// Source size in bytes.
    #[wasm_bindgen(getter, js_name = sourceLength)]
    #[must_use]
    pub fn source_length(&self) -> usize {
        self.source_len
    }

    /// Rendered output bytes. HTML is UTF-8; PDF is binary.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    /// Recoverable parser and rendering diagnostics as stable JSON.
    #[wasm_bindgen(js_name = diagnosticsJson)]
    #[must_use]
    pub fn diagnostics_json(&self) -> String {
        self.diagnostics_json.clone()
    }
}

/// Dependency-free capability contract as JSON.
#[wasm_bindgen(js_name = capabilities)]
#[must_use]
pub fn capabilities() -> String {
    wasm::capabilities_json()
}

/// Source-owned defaults for the ergonomic browser facade. Existing render
/// bindings still accept resolved options, so explicit `toc: false` is never
/// mistaken for an omitted host setting.
#[wasm_bindgen(js_name = sourceMetadata)]
#[must_use]
pub fn source_metadata(markdown: &str) -> String {
    wasm::source_metadata(markdown).to_json()
}

/// Compute the engine's document intelligence, readability, outline, and
/// structural-lint report without rendering a second time in the host.
#[wasm_bindgen(js_name = documentStats)]
#[must_use]
pub fn document_stats(markdown: &str) -> String {
    let document = parse_markdown(markdown);
    compute_doc_stats(markdown, &document).to_json()
}

/// Compute document intelligence using the requested source dialect.
/// An omitted profile preserves the exact legacy report. Explicit profiles
/// select the grammar before parsing and apply the same authoring transform
/// as publication, so definition-list delimiters and page-break comments have
/// their selected meanings before the document is counted.
///
/// # Errors
/// Rejects an unknown authoring profile before parsing the source.
#[wasm_bindgen(js_name = documentStatsProfiled)]
pub fn document_stats_profiled(
    markdown: &str,
    authoring_profile: Option<String>,
) -> std::result::Result<String, JsValue> {
    document_stats_profiled_inner(markdown, authoring_profile.as_deref()).map_err(JsValue::from_str)
}

fn document_stats_profiled_inner(
    markdown: &str,
    authoring_profile: Option<&str>,
) -> Result<String, &'static str> {
    let profile = parse_authoring_profile(authoring_profile)?;
    if profile.is_none() {
        return Ok(document_stats(markdown));
    }
    let document = crate::parse_markdown_with_profile(markdown, profile);
    let document = crate::apply_profile(&document, profile);
    Ok(compute_doc_stats(markdown, &document).to_json())
}

/// Build the deterministic search index used by static-document experiences.
#[wasm_bindgen(js_name = searchIndex)]
#[must_use]
pub fn search_index(markdown: &str) -> String {
    let document = parse_markdown(markdown);
    search_index_json(&build_search_index(&document))
}

/// Compute a semantic AST diff and return its stable JSON contract.
#[wasm_bindgen(js_name = semanticDiff)]
#[must_use]
pub fn semantic_diff(
    old_markdown: &str,
    new_markdown: &str,
    old_name: Option<String>,
    new_name: Option<String>,
) -> String {
    let old = parse_markdown(old_markdown);
    let new = parse_markdown(new_markdown);
    compute_diff(
        &old,
        &new,
        old_name.as_deref().unwrap_or("Before"),
        new_name.as_deref().unwrap_or("Current"),
    )
    .to_json()
}

/// Render a semantic AST diff as a self-contained visual HTML document.
#[wasm_bindgen(js_name = renderSemanticDiffHtml)]
#[must_use]
pub fn render_semantic_diff_html(
    old_markdown: &str,
    new_markdown: &str,
    old_name: Option<String>,
    new_name: Option<String>,
) -> FmdRenderResult {
    let old = parse_markdown(old_markdown);
    let new = parse_markdown(new_markdown);
    let diff = compute_diff(
        &old,
        &new,
        old_name.as_deref().unwrap_or("Before"),
        new_name.as_deref().unwrap_or("Current"),
    );
    artifact_result(
        "diff-html",
        "text/html; charset=utf-8",
        "html",
        diff.to_html(&Theme::default()).into_bytes(),
        old_markdown.len() + new_markdown.len(),
        "[]".to_string(),
    )
}

/// Run the exact PDF verification pipeline and keep only authoring-time
/// accessibility findings.
#[wasm_bindgen(js_name = accessibilityAudit)]
pub fn accessibility_audit(markdown: &str) -> std::result::Result<String, JsValue> {
    let document = parse_markdown(markdown);
    let report =
        crate::verify::verify_pdf(&document, &crate::PdfOptions::default()).ok_or_else(|| {
            JsValue::from_str("accessibility audit could not materialize the document")
        })?;
    Ok(crate::verify::to_json(&crate::verify::filter_a11y(report)))
}

/// Run the authoring accessibility audit using the requested source dialect.
/// PDF layout keeps the existing audit defaults; only the Markdown authoring
/// profile changes. This is not a verification of a workspace's configured
/// assets, typography, archival settings or final exported PDF.
///
/// # Errors
/// Rejects an unknown authoring profile before parsing, or a document that the
/// existing PDF verification pipeline cannot materialize.
#[wasm_bindgen(js_name = accessibilityAuditProfiled)]
pub fn accessibility_audit_profiled(
    markdown: &str,
    authoring_profile: Option<String>,
) -> std::result::Result<String, JsValue> {
    accessibility_audit_profiled_inner(markdown, authoring_profile.as_deref())
        .map_err(JsValue::from_str)
}

fn accessibility_audit_profiled_inner(
    markdown: &str,
    authoring_profile: Option<&str>,
) -> Result<String, &'static str> {
    let profile = parse_authoring_profile(authoring_profile)?;
    let document = crate::parse_markdown_with_profile(markdown, profile);
    let options = crate::PdfOptions {
        profile,
        ..crate::PdfOptions::default()
    };
    let report = crate::verify::verify_pdf(&document, &options)
        .ok_or("accessibility audit could not materialize the document")?;
    Ok(crate::verify::to_json(&crate::verify::filter_a11y(report)))
}

/// Render a standalone vector poster with glyph outlines embedded as paths.
#[wasm_bindgen(js_name = renderSvgConfigured)]
pub fn render_svg_configured(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    font_scale: Option<f64>,
    max_width_pt: Option<f64>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    svg::render_with_options(
        markdown,
        &options,
        finite_f32(max_width_pt).unwrap_or(612.0),
    )
    .map_err(render_error_to_js)
}

/// Render an EPUB 3 e-book through the same parser and HTML theme model.
#[wasm_bindgen(js_name = renderEpubConfigured)]
pub fn render_epub_configured(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    lang: Option<String>,
    font_scale: Option<f64>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.lang = empty_to_none(lang);
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    let document = parse_markdown(markdown);
    let bytes = render_epub(&document, &options.html_options()).map_err(render_error_to_js)?;
    Ok(artifact_result(
        "epub",
        "application/epub+zip",
        "epub",
        bytes,
        markdown.len(),
        "[]".to_string(),
    ))
}

/// Render a self-hosting, single-file HTML workspace with its own editor,
/// preview, intelligence panel, and print/PDF path.
#[cfg_attr(
    feature = "wasm-workspace",
    wasm_bindgen(js_name = renderInteractiveHtmlConfigured)
)]
pub fn render_interactive_html_configured(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    lang: Option<String>,
    font_scale: Option<f64>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.lang = empty_to_none(lang);
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    let document = parse_markdown(markdown);
    let html = render_interactive_html_checked(&document, markdown, &options.html_options())
        .map_err(render_error_to_js)?;
    Ok(artifact_result(
        "interactive-html",
        "text/html; charset=utf-8",
        "html",
        html.into_bytes(),
        markdown.len(),
        "[]".to_string(),
    ))
}

/// Render an editable workspace with persistent HTML styling and explicit
/// resources. The preview is isolated from application controls; subsequent
/// edits use the documented lightweight parser with the same fonts and styles.
///
/// # Errors
/// Rejects raw HTML passthrough, invalid resources/options and oversized inputs.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "wasm-workspace", wasm_bindgen(js_name = renderInteractiveHtmlConfiguredAdvanced))]
pub fn render_interactive_html_configured_advanced(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_interactive_html_configured_profiled(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        None,
    )
}

/// Render a self-contained editable workspace with an explicit authoring
/// grammar. The native preview and saved offline editor receive the same
/// profile before parsing; styles, resources and safe-HTML limits are retained.
///
/// The original six- and twenty-argument bindings keep their signatures and
/// extension-enabled default. An absent profile produces the same bytes as
/// the advanced binding, including its isolated styled preview.
///
/// # Errors
/// Rejects an unknown authoring profile before resource admission, then the
/// same invalid options, resources and limits as the advanced binding.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(
    feature = "wasm-workspace",
    wasm_bindgen(js_name = renderInteractiveHtmlConfiguredProfiled)
)]
pub fn render_interactive_html_configured_profiled(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    authoring_profile: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_interactive_html_configured_appearance(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        authoring_profile,
        None,
    )
}

/// Render a self-contained editable workspace with the shared document palette.
/// Fixed presets remain part of the saved presentation through edits, printing
/// and reopening, independently of the editor's own light/dark controls. An
/// automatic or omitted appearance retains the reader's viewing preference.
///
/// The existing workspace bindings keep their signatures and output when this
/// selector is omitted. Explicit appearance uses the isolated styled preview,
/// including when the automatic preset resolves to the default theme.
///
/// # Errors
/// Rejects unknown appearance and authoring-profile selectors before admitting
/// resources, then applies the configured workspace's existing input limits.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(
    feature = "wasm-workspace",
    wasm_bindgen(js_name = renderInteractiveHtmlConfiguredAppearance)
)]
pub fn render_interactive_html_configured_appearance(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    authoring_profile: Option<String>,
    appearance: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let appearance = parse_appearance(appearance.as_deref()).map_err(JsValue::from_str)?;
    let authoring_profile =
        parse_authoring_profile(authoring_profile.as_deref()).map_err(JsValue::from_str)?;
    if allow_raw_html {
        return Err(JsValue::from_str(
            "Interactive workspaces require safe Markdown; allowRawHtml must be false",
        ));
    }
    const MIB: usize = 1024 * 1024;
    let fonts = [
        &body_regular,
        &body_bold,
        &body_italic,
        &body_bold_italic,
        &mono_regular,
    ];
    let resource_bytes = fonts.iter().fold(image_bytes_flat.len(), |total, bytes| {
        total.saturating_add(bytes.len())
    });
    if markdown.len() > 32 * MIB
        || custom_css.as_ref().is_some_and(|css| css.len() > MIB)
        || title.as_ref().is_some_and(|text| text.len() > 65536)
        || lang.as_ref().is_some_and(|text| text.len() > 1024)
        || fonts.iter().any(|font| font.len() > 32 * MIB)
        || resource_bytes > 128 * MIB
        || image_destinations.len() > 4096
        || image_bytes_lengths
            .iter()
            .any(|&len| len as usize > 32 * MIB)
        || image_destinations.iter().any(|key| key.len() > 8192)
        || image_destinations
            .iter()
            .fold(0usize, |n, key| n.saturating_add(key.len()))
            > 65536
    {
        return Err(JsValue::from_str(
            "Interactive workspace exceeds its source, settings or resource byte limit",
        ));
    }
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    apply_appearance(&mut options, appearance);
    options.profile = authoring_profile;
    options.title = nonempty_verbatim(title);
    options.custom_css = nonempty_verbatim(custom_css);
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    options.lang = empty_to_none(lang);
    options.toc = toc;
    options.toc_depth = heading_depth(toc_depth)?;
    if let Some(format) = empty_to_none(html_font_format) {
        options.html_font_format = crate::HtmlFontFormat::parse(&format)
            .ok_or_else(|| JsValue::from_str("htmlFontFormat must be ttf, woff1 or woff2"))?;
    }
    for (destination, bytes) in
        split_nonempty_image_assets(&image_destinations, &image_bytes_flat, &image_bytes_lengths)
            .map_err(JsValue::from_str)?
    {
        options = options
            .with_pdf_image_asset(destination.to_string(), bytes.to_vec())
            .map_err(render_error_to_js)?;
    }
    apply_font_assets(
        &mut options,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
    )?;
    apply_font_weights(&mut options, &font_weights)?;
    let document = crate::parse_markdown_with_profile(markdown, options.profile);
    let html_options = options.html_options();
    html_options
        .font_assets
        .validate()
        .map_err(render_error_to_js)?;
    crate::html::validate_editable_font_usage(&html_options).map_err(render_error_to_js)?;
    let html =
        crate::interactive::render_interactive_html_advanced(&document, markdown, &html_options);
    if html.len() > 256 * MIB {
        return Err(JsValue::from_str(
            "Interactive workspace output exceeds 256 MiB",
        ));
    }
    Ok(artifact_result(
        "interactive-html",
        "text/html; charset=utf-8",
        "html",
        html.into_bytes(),
        markdown.len(),
        "[]".to_string(),
    ))
}

/// Compile in-memory Markdown files into a deterministic, zero-JavaScript HTML
/// site ZIP. The host owns file selection; the core owns include expansion,
/// link rewriting, navigation, parsing, rendering, and the search index.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "wasm-book", wasm_bindgen(js_name = renderBookSite))]
pub fn render_book_site(
    paths: Vec<String>,
    sources: Vec<String>,
    title: Option<String>,
    font: Option<String>,
    dark_mode: Option<String>,
    font_scale: Option<f64>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let source_len = sources.iter().map(String::len).sum();
    let book = in_memory_book(paths, sources)?;
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    let html_options = options.html_options();
    let known_pages: BTreeSet<String> = book
        .chapters
        .iter()
        .map(|chapter| chapter.out_name.clone())
        .collect();
    let mut archive = ZipWriter::new();
    for chapter in &book.chapters {
        let mut document = chapter.doc.clone();
        rewrite_links_for_site(&mut document, &known_pages);
        let html = render_html_document(&document, &html_options).map_err(render_error_to_js)?;
        let html = inject_book_nav(&html, &book, &chapter.out_name);
        archive.add_deflated(&chapter.out_name, html.as_bytes());
    }
    let first = &book.chapters[0];
    let first_name = crate::book::escape_attr_pub(&first.out_name);
    let first_text = crate::book::escape_text_pub(&first.title);
    let index = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0; url={first_name}\"><title>{first_text}</title></head><body><p>Open <a href=\"{first_name}\">{first_text}</a>.</p></body></html>\n"
    );
    archive.add_deflated("index.html", index.as_bytes());
    let merged = book_pdf_document(&book);
    let index_json = search_index_json(&build_search_index(&merged));
    archive.add_deflated("search-index.json", index_json.as_bytes());
    let receipt = book_receipt_json(&book);
    archive.add_deflated("frankenmarkdown-receipt.json", receipt.as_bytes());
    Ok(artifact_result(
        "book-site",
        "application/zip",
        "zip",
        archive.finish(),
        source_len,
        "[]".to_string(),
    ))
}

/// Compile in-memory Markdown files into one continuous, bookmarked PDF book.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "wasm-book", wasm_bindgen(js_name = renderBookPdf))]
pub fn render_book_pdf(
    paths: Vec<String>,
    sources: Vec<String>,
    title: Option<String>,
    author: Option<String>,
    font: Option<String>,
    dark_mode: Option<String>,
    font_scale: Option<f64>,
    page_numbers: bool,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let source_len = sources.iter().map(String::len).sum();
    let book = in_memory_book(paths, sources)?;
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.author = nonempty_verbatim(author);
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    options.toc = true;
    options.page_numbers = page_numbers;
    let report = crate::book::render_book_pdf_reported(&book, &options.pdf_options())
        .map_err(render_error_to_js)?;
    Ok(book_pdf_artifact_result(report, source_len))
}

/// Render Markdown to self-contained HTML using default browser-safe options.
///
/// # Errors
/// Returns a JavaScript error when rendering fails.
#[wasm_bindgen(js_name = renderHtml)]
pub fn render_html(markdown: &str) -> std::result::Result<FmdRenderResult, JsValue> {
    render_html_configured(markdown, None, None, None, None, false)
}

/// Render Markdown to PDF using default browser-safe options.
///
/// # Errors
/// Returns a JavaScript error when rendering fails.
#[wasm_bindgen(js_name = renderPdf)]
pub fn render_pdf(markdown: &str) -> std::result::Result<FmdRenderResult, JsValue> {
    render_pdf_configured(markdown, None, None, None, None, None, false, false)
}

/// Render Markdown to self-contained HTML with browser package options.
///
/// # Errors
/// Returns a JavaScript error when options are invalid or rendering fails.
#[wasm_bindgen(js_name = renderHtmlConfigured)]
pub fn render_html_configured(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.custom_css = custom_css;
    options.allow_raw_html = allow_raw_html;
    wasm::render_html(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to self-contained HTML with browser package options and
/// caller-supplied font bytes.
///
/// Empty byte arrays mean "use bundled fallback" for that slot.
///
/// # Errors
/// Returns a JavaScript error when options are invalid or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredWithFonts)]
pub fn render_html_configured_with_fonts(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.custom_css = custom_css;
    options.allow_raw_html = allow_raw_html;
    apply_font_assets(
        &mut options,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
    )?;
    apply_font_weights(&mut options, &font_weights)?;
    wasm::render_html(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to self-contained HTML with fonts and any number of host
/// image assets (data-URI inlined). Parallel image arrays match the PDF multi
/// ABI so the JS wrapper can share flattening.
///
/// # Errors
/// Returns a JavaScript error when the image arrays are inconsistent, an option
/// is invalid, or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredMulti)]
pub fn render_html_configured_multi(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.custom_css = custom_css;
    options.allow_raw_html = allow_raw_html;
    for (destination, bytes) in
        split_nonempty_image_assets(&image_destinations, &image_bytes_flat, &image_bytes_lengths)
            .map_err(JsValue::from_str)?
    {
        options = options
            .with_pdf_image_asset(destination.to_string(), bytes.to_vec())
            .map_err(render_error_to_js)?;
    }
    apply_font_assets(
        &mut options,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
    )?;
    apply_font_weights(&mut options, &font_weights)?;
    wasm::render_html(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to self-contained HTML with the complete browser option
/// set, including the core-owned uniform typographic scale.
///
/// This additive entry point keeps the original narrow ABI stable while giving
/// the ergonomic JavaScript wrapper one canonical path for fonts, images, and
/// type scale. The scale is interpreted by [`WasmRenderOptions`] and therefore
/// changes the Rust-generated theme rather than patching the returned HTML.
///
/// # Errors
/// Returns a JavaScript error when parallel image arrays are inconsistent, a
/// font asset is invalid, the scale is not positive and finite, or rendering
/// fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredAdvanced)]
pub fn render_html_configured_advanced(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    font_embedding: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_html_configured_profiled(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        font_embedding,
        None,
    )
}

/// Render with an explicit Markdown authoring profile and the complete
/// resource/format options. Existing bindings retain their original signatures.
///
/// An absent profile keeps every supported construct; `commonmark-gfm` keeps
/// definition-list syntax as paragraphs and `gfm-plus` enables definition lists.
/// This selection does not change raw-HTML safety or PDF/A policy.
///
/// # Errors
/// Rejects an unknown authoring profile and the same invalid options, resources
/// and rendering failures as the existing configured binding.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredProfiled)]
pub fn render_html_configured_profiled(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    font_embedding: Option<String>,
    authoring_profile: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_html_configured_metadata(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        font_embedding,
        authoring_profile,
        None,
    )
}

/// Render HTML with resolved publication metadata, resources and an optional
/// authoring profile. Hosts resolve frontmatter defaults below explicit options
/// before calling this binding, as they do for PDF and EPUB publication.
///
/// This additive binding preserves every existing HTML binding's signature and
/// output when no author is supplied. Author text is escaped by the shared HTML
/// renderer; an empty string omits the metadata element.
///
/// # Errors
/// Rejects an unknown authoring profile and the same invalid options, resources
/// and rendering failures as the existing configured binding.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredMetadata)]
pub fn render_html_configured_metadata(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    font_embedding: Option<String>,
    authoring_profile: Option<String>,
    author: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_html_configured_appearance(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        font_embedding,
        authoring_profile,
        author,
        None,
    )
}

/// Render HTML with a selected shared appearance and full publication options.
///
/// The final selector uses the same built-in palettes as native rendering.
/// Omission preserves the prior binding's output and all existing arguments.
///
/// # Errors
/// Rejects unknown appearance names before parsing or loading resources, and
/// retains the existing option, resource and rendering errors.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredAppearance)]
pub fn render_html_configured_appearance(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    font_embedding: Option<String>,
    authoring_profile: Option<String>,
    author: Option<String>,
    appearance: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_html_configured_source(
        markdown,
        font,
        dark_mode,
        title,
        custom_css,
        allow_raw_html,
        font_scale,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        lang,
        toc,
        toc_depth,
        html_font_format,
        font_embedding,
        authoring_profile,
        author,
        appearance,
        false,
    )
}

/// Render with source-aware smart punctuation and all existing publication options.
/// Earlier exports delegate with punctuation disabled, preserving their ABI.
/// Escaped punctuation, character references, code and destinations stay literal.
///
/// # Errors
/// Retains the option, resource and rendering errors of the appearance binding.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderHtmlConfiguredSource)]
pub fn render_html_configured_source(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    custom_css: Option<String>,
    allow_raw_html: bool,
    font_scale: Option<f64>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    html_font_format: Option<String>,
    font_embedding: Option<String>,
    authoring_profile: Option<String>,
    author: Option<String>,
    appearance: Option<String>,
    smart_punctuation: bool,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let appearance = parse_appearance(appearance.as_deref()).map_err(JsValue::from_str)?;
    let authoring_profile =
        parse_authoring_profile(authoring_profile.as_deref()).map_err(JsValue::from_str)?;
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    apply_appearance(&mut options, appearance);
    options.profile = authoring_profile;
    options.smart_punctuation = smart_punctuation;
    options.font_embedding = font_embedding
        .as_deref()
        .map(|value| {
            crate::FontEmbedding::parse(value)
                .ok_or_else(|| JsValue::from_str("fontEmbedding must be subset or full"))
        })
        .transpose()?
        .unwrap_or_default();
    options.title = nonempty_verbatim(title);
    options.author = nonempty_verbatim(author);
    options.custom_css = custom_css;
    options.allow_raw_html = allow_raw_html;
    options.font_scale = positive_f32(font_scale, "fontScale")?;
    options.lang = empty_to_none(lang);
    options.toc = toc;
    options.toc_depth = heading_depth(toc_depth)?;
    if let Some(format) = empty_to_none(html_font_format) {
        options.html_font_format = crate::HtmlFontFormat::parse(&format).ok_or_else(|| {
            JsValue::from_str("htmlFontFormat must be \"ttf\", \"woff1\" or \"woff2\"")
        })?;
    }
    for (destination, bytes) in
        split_nonempty_image_assets(&image_destinations, &image_bytes_flat, &image_bytes_lengths)
            .map_err(JsValue::from_str)?
    {
        options = options
            .with_pdf_image_asset(destination.to_string(), bytes.to_vec())
            .map_err(render_error_to_js)?;
    }
    apply_font_assets(
        &mut options,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
    )?;
    apply_font_weights(&mut options, &font_weights)?;
    wasm::render_html(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to PDF with browser package options.
///
/// # Errors
/// Returns a JavaScript error when options are invalid or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderPdfConfigured)]
pub fn render_pdf_configured(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    author: Option<String>,
    metadata_epoch_seconds: Option<f64>,
    allow_raw_html: bool,
    code_line_numbers: bool,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let options = pdf_options_configured(
        font,
        dark_mode,
        title,
        author,
        metadata_epoch_seconds,
        allow_raw_html,
        code_line_numbers,
        None,
        None,
        None,
    )?;
    wasm::render_pdf(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to PDF with one browser-supplied image asset.
///
/// This dependency-free adapter is intentionally narrow: callers pass bytes
/// they already own (for example from a file picker or fetch handled outside
/// the core). The renderer never touches the browser filesystem or network.
///
/// # Errors
/// Returns a JavaScript error when options are invalid or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderPdfConfiguredWithImage)]
pub fn render_pdf_configured_with_image(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    author: Option<String>,
    metadata_epoch_seconds: Option<f64>,
    allow_raw_html: bool,
    code_line_numbers: bool,
    image_destination: String,
    image_bytes: Vec<u8>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_pdf_configured_with_assets(
        markdown,
        font,
        dark_mode,
        title,
        author,
        metadata_epoch_seconds,
        allow_raw_html,
        code_line_numbers,
        image_destination,
        image_bytes,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
}

/// Render Markdown to PDF with browser package options, one optional image
/// asset, and caller-supplied font bytes.
///
/// Empty image destination/bytes means "no image asset"; empty font byte arrays
/// mean "use bundled fallback" for that slot.
///
/// # Errors
/// Returns a JavaScript error when options are invalid or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderPdfConfiguredWithAssets)]
pub fn render_pdf_configured_with_assets(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    author: Option<String>,
    metadata_epoch_seconds: Option<f64>,
    allow_raw_html: bool,
    code_line_numbers: bool,
    image_destination: String,
    image_bytes: Vec<u8>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    let mut options = pdf_options_configured(
        font,
        dark_mode,
        title,
        author,
        metadata_epoch_seconds,
        allow_raw_html,
        code_line_numbers,
        None,
        None,
        None,
    )?;
    if !image_destination.trim().is_empty() || !image_bytes.is_empty() {
        options = options
            .with_pdf_image_asset(image_destination, image_bytes)
            .map_err(render_error_to_js)?;
    }
    apply_font_assets(
        &mut options,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
    )?;
    wasm::render_pdf(markdown, &options)
        .map(render_result)
        .map_err(render_error_to_js)
}

/// Render Markdown to PDF with browser package options, ANY number of image
/// assets, and caller-supplied font bytes. This is the general form the JS
/// wrapper uses so multi-image documents reach native↔WASM parity (the
/// single-image entry points above remain for a narrower ABI).
///
/// Images arrive as three parallel arrays — a destination per image, all image
/// bytes concatenated, and the byte length of each image — because wasm-bindgen
/// cannot pass a `Vec<Vec<u8>>` directly. Empty font byte arrays mean "use
/// bundled fallback" for that slot.
///
/// # Errors
/// Returns a JavaScript error when the image arrays are inconsistent, an option
/// is invalid, or rendering fails.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = renderPdfConfiguredMulti)]
pub fn render_pdf_configured_multi(
    markdown: &str,
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    author: Option<String>,
    metadata_epoch_seconds: Option<f64>,
    allow_raw_html: bool,
    code_line_numbers: bool,
    image_destinations: Vec<String>,
    image_bytes_flat: Vec<u8>,
    image_bytes_lengths: Vec<u32>,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
    font_weights: Vec<u32>,
    base_font_size: Option<f64>,
    heading_scale: Option<f64>,
    table_font_size: Option<f64>,
    page_numbers: bool,
    font_scale: Option<f64>,
    lang: Option<String>,
    toc: bool,
    toc_depth: Option<u32>,
    fit_to_pages: Option<u32>,
    microtype_protrusion: bool,
    typography: Option<String>,
) -> std::result::Result<FmdRenderResult, JsValue> {
    render_pdf_configured_page(
        markdown,
        font,
        dark_mode,
        title,
        author,
        metadata_epoch_seconds,
        allow_raw_html,
        code_line_numbers,
        image_destinations,
        image_bytes_flat,
        image_bytes_lengths,
        body_regular,
        body_bold,
        body_italic,
        body_bold_italic,
        mono_regular,
        font_weights,
        base_font_size,
        heading_scale,
        table_font_size,
        page_numbers,
        font_scale,
        lang,
        toc,
        toc_depth,
        fit_to_pages,
        microtype_protrusion,
        Vec::new(),
        typography,
    )
}

#[allow(clippy::too_many_arguments)]
fn pdf_options_configured(
    font: Option<String>,
    dark_mode: Option<String>,
    title: Option<String>,
    author: Option<String>,
    metadata_epoch_seconds: Option<f64>,
    allow_raw_html: bool,
    code_line_numbers: bool,
    base_font_size: Option<f64>,
    heading_scale: Option<f64>,
    table_font_size: Option<f64>,
) -> std::result::Result<WasmRenderOptions, JsValue> {
    let mut options = options_with_font_and_dark_mode(font, dark_mode)?;
    options.title = nonempty_verbatim(title);
    options.author = nonempty_verbatim(author);
    options.metadata_epoch_seconds = parse_epoch(metadata_epoch_seconds)?;
    options.allow_raw_html = allow_raw_html;
    options.code_line_numbers = code_line_numbers;
    options.base_font_size = finite_f32(base_font_size);
    options.heading_scale = finite_f32(heading_scale);
    options.table_font_size = finite_f32(table_font_size);
    Ok(options)
}

/// Reject non-finite host floats up front so the deterministic clamps in
/// [`crate::theme::TypeScale::resolve`] never see NaN/inf.
fn finite_f32(value: Option<f64>) -> Option<f32> {
    value.and_then(|v| {
        if !v.is_finite() {
            return None;
        }
        let f = v as f32;
        f.is_finite().then_some(f)
    })
}

fn positive_f32(
    value: Option<f64>,
    option_name: &str,
) -> std::result::Result<Option<f32>, JsValue> {
    let Some(value) = value else { return Ok(None) };
    if !value.is_finite() || value <= 0.0 {
        return Err(JsValue::from_str(&format!(
            "{option_name} must be a positive finite number"
        )));
    }
    let value = value as f32;
    if !value.is_finite() {
        return Err(JsValue::from_str(&format!(
            "{option_name} must fit in a finite 32-bit float"
        )));
    }
    Ok(Some(value))
}

fn heading_depth(value: Option<u32>) -> std::result::Result<Option<u8>, JsValue> {
    let Some(value) = value else { return Ok(None) };
    if !(1..=6).contains(&value) {
        return Err(JsValue::from_str(
            "tocDepth must be an integer from 1 through 6",
        ));
    }
    Ok(Some(value as u8))
}

fn optional_positive_usize(
    value: Option<u32>,
    option_name: &str,
) -> std::result::Result<Option<usize>, JsValue> {
    let Some(value) = value else { return Ok(None) };
    if value == 0 {
        return Err(JsValue::from_str(&format!(
            "{option_name} must be a positive integer"
        )));
    }
    Ok(Some(value as usize))
}

fn options_with_font_and_dark_mode(
    font: Option<String>,
    dark_mode: Option<String>,
) -> std::result::Result<WasmRenderOptions, JsValue> {
    let mut options = options_with_font(font)?;
    if let Some(policy) = empty_to_none(dark_mode) {
        options = options.with_dark_mode(parse_dark_mode(&policy)?);
    }
    Ok(options)
}

fn options_with_font(font: Option<String>) -> std::result::Result<WasmRenderOptions, JsValue> {
    match empty_to_none(font) {
        Some(name) => WasmRenderOptions {
            theme: Theme::default(),
            ..WasmRenderOptions::default()
        }
        .with_font_name(&name)
        .map_err(render_error_to_js),
        None => Ok(WasmRenderOptions::default()),
    }
}

fn parse_dark_mode(value: &str) -> std::result::Result<DarkModePolicy, JsValue> {
    match value.trim().to_ascii_lowercase().as_str() {
        "auto" | "system" => Ok(DarkModePolicy::Auto),
        "disabled" | "disable" | "off" | "light" => Ok(DarkModePolicy::Disabled),
        _ => Err(JsValue::from_str("darkMode must be 'auto' or 'disabled'")),
    }
}

fn apply_font_assets(
    options: &mut WasmRenderOptions,
    body_regular: Vec<u8>,
    body_bold: Vec<u8>,
    body_italic: Vec<u8>,
    body_bold_italic: Vec<u8>,
    mono_regular: Vec<u8>,
) -> std::result::Result<(), JsValue> {
    set_font_asset(options, FontAssetSlot::BodyRegular, body_regular)?;
    set_font_asset(options, FontAssetSlot::BodyBold, body_bold)?;
    set_font_asset(options, FontAssetSlot::BodyItalic, body_italic)?;
    set_font_asset(options, FontAssetSlot::BodyBoldItalic, body_bold_italic)?;
    set_font_asset(options, FontAssetSlot::MonoRegular, mono_regular)
}

fn set_font_asset(
    options: &mut WasmRenderOptions,
    slot: FontAssetSlot,
    bytes: Vec<u8>,
) -> std::result::Result<(), JsValue> {
    if bytes.is_empty() {
        return Ok(());
    }
    options
        .font_assets
        .set_slot(slot, bytes)
        .map_err(render_error_to_js)
}

/// Parallel CSS `font-weight` pins for the five slots. Empty means "no pins".
/// Length 5: 0 = unset, 1..=1000 = pin. Any other length is invalid.
fn apply_font_weights(
    options: &mut WasmRenderOptions,
    weights: &[u32],
) -> std::result::Result<(), JsValue> {
    if weights.is_empty() {
        return Ok(());
    }
    if weights.len() != FontAssetSlot::ALL.len() {
        return Err(JsValue::from_str(
            "font_weights must be empty or a 5-element array (body-regular, body-bold, body-italic, body-bold-italic, mono-regular)",
        ));
    }
    for (slot, &weight) in FontAssetSlot::ALL.iter().zip(weights.iter()) {
        if weight == 0 {
            continue;
        }
        let weight = u16::try_from(weight).map_err(|_| {
            JsValue::from_str("font slot weight must be an integer 1..=1000 (0 means unset)")
        })?;
        options
            .font_assets
            .set_slot_weight(*slot, weight)
            .map_err(render_error_to_js)?;
    }
    Ok(())
}

fn split_nonempty_image_assets<'a>(
    image_destinations: &'a [String],
    image_bytes_flat: &'a [u8],
    image_bytes_lengths: &[u32],
) -> std::result::Result<Vec<(&'a str, &'a [u8])>, &'static str> {
    if image_destinations.len() != image_bytes_lengths.len() {
        return Err("image_destinations and image_bytes_lengths must have the same length");
    }

    let mut offset = 0usize;
    let mut assets = Vec::new();
    for (destination, &len) in image_destinations.iter().zip(image_bytes_lengths.iter()) {
        let len = len as usize;
        let end = offset
            .checked_add(len)
            .ok_or("image byte lengths overflow the flattened buffer")?;
        let bytes = image_bytes_flat
            .get(offset..end)
            .ok_or("flattened image bytes are shorter than declared")?;
        offset = end;
        // A fully-empty entry is a "no image" placeholder; skip it.
        if destination.trim().is_empty() && bytes.is_empty() {
            continue;
        }
        assets.push((destination.as_str(), bytes));
    }

    if offset != image_bytes_flat.len() {
        return Err("flattened image bytes are longer than the declared lengths");
    }
    Ok(assets)
}

fn empty_to_none(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

/// Map an absent or empty JS string to `None`, but preserve any non-empty value
/// VERBATIM — including surrounding whitespace. Titles and authors
/// must reach the renderer byte-for-byte identical to the native CLI, which
/// passes them through untouched; trimming (as `empty_to_none` does for
/// enum-like values) would break native↔WASM output parity for padded metadata
/// such as `"  Draft  "`. Ordinary HTML stylesheet replacements bypass this
/// helper: `Some("")` explicitly disables their default stylesheet.
fn nonempty_verbatim(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}

fn parse_epoch(value: Option<f64>) -> std::result::Result<Option<u64>, JsValue> {
    parse_epoch_u64(value).map_err(JsValue::from_str)
}

fn parse_epoch_u64(value: Option<f64>) -> std::result::Result<Option<u64>, &'static str> {
    const JS_MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    match value {
        Some(epoch) if epoch.is_finite() && epoch >= 0.0 && epoch.fract() == 0.0 => {
            if epoch > JS_MAX_SAFE_INTEGER {
                Err("metadataEpochSeconds must be <= Number.MAX_SAFE_INTEGER")
            } else {
                Ok(Some(epoch as u64))
            }
        }
        Some(_) => Err("metadataEpochSeconds must be a finite non-negative integer"),
        None => Ok(None),
    }
}

fn artifact_result(
    format: &str,
    mime_type: &str,
    extension: &str,
    bytes: Vec<u8>,
    source_len: usize,
    diagnostics_json: String,
) -> FmdRenderResult {
    FmdRenderResult {
        bytes,
        diagnostics_json,
        extension: extension.to_string(),
        format: format.to_string(),
        mime_type: mime_type.to_string(),
        source_len,
    }
}

fn in_memory_book(
    paths: Vec<String>,
    sources: Vec<String>,
) -> std::result::Result<crate::Book, JsValue> {
    if paths.len() != sources.len() {
        return Err(JsValue::from_str(
            "book paths and sources must have the same length",
        ));
    }
    if paths.is_empty() {
        return Err(JsValue::from_str("book needs at least one Markdown file"));
    }

    let mut ordered = Vec::with_capacity(paths.len());
    let mut files = BTreeMap::new();
    for (path, source) in paths.into_iter().zip(sources) {
        let normalized = normalize_book_path(&path).map_err(JsValue::from_str)?;
        if files.insert(normalized.clone(), source).is_some() {
            return Err(JsValue::from_str(&format!(
                "book contains the same normalized path twice: {normalized}"
            )));
        }
        ordered.push(normalized);
    }

    let mut inputs = Vec::with_capacity(ordered.len());
    for root_path in &ordered {
        let source = files
            .get(root_path)
            .ok_or_else(|| JsValue::from_str("ordered book path must exist in in-memory map"))?;
        let expanded = crate::transclude::expand_includes(source, &|requested, origin| {
            let including = if origin == "<input>" {
                root_path.as_str()
            } else {
                origin
            };
            let resolved = resolve_book_include(including, requested)?;
            Ok(files
                .get(&resolved)
                .map(|contents| (contents.clone(), resolved)))
        })
        .map_err(render_error_to_js)?;
        inputs.push(BookInput {
            path: root_path.clone(),
            source: expanded,
        });
    }
    build_book(&inputs).map_err(render_error_to_js)
}

fn resolve_book_include(origin: &str, requested: &str) -> std::result::Result<String, String> {
    if requested.starts_with('/') || requested.starts_with('\\') {
        return Err("include_escape: absolute paths are outside the selected book".to_string());
    }
    let parent = origin.rsplit_once('/').map_or("", |(parent, _)| parent);
    let joined = if parent.is_empty() {
        requested.to_string()
    } else {
        format!("{parent}/{requested}")
    };
    normalize_book_path(&joined).map_err(|detail| format!("include_escape: {detail}"))
}

fn normalize_book_path(path: &str) -> std::result::Result<String, &'static str> {
    let path = path.trim().replace('\\', "/");
    if path.is_empty() {
        return Err("book file path cannot be empty");
    }
    if path.starts_with('/') || path.contains(':') {
        return Err("book paths must be relative to the selected document group");
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err("path leaves the selected document group");
                }
            }
            value => segments.push(value),
        }
    }
    if segments.is_empty() {
        return Err("book file path cannot resolve to the document-group root");
    }
    let normalized = segments.join("/");
    if !normalized.ends_with(".md") && !normalized.ends_with(".markdown") {
        return Err("book files must use .md or .markdown extensions");
    }
    Ok(normalized)
}

fn book_receipt_json(book: &crate::Book) -> String {
    let mut out = format!(
        "{{\"schema\":\"fmd-book-receipt-v1\",\"chapter_count\":{},\"chapters\":[",
        book.chapters.len()
    );
    for (index, chapter) in book.chapters.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"path\":\"");
        push_json_escaped(&mut out, &chapter.path);
        out.push_str("\",\"title\":\"");
        push_json_escaped(&mut out, &chapter.title);
        out.push_str("\",\"output\":\"");
        push_json_escaped(&mut out, &chapter.out_name);
        out.push_str("\"}");
    }
    out.push_str("]}");
    out
}

fn push_json_escaped(out: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c <= '\u{1f}' => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

fn render_result(output: wasm::WasmRenderOutput) -> FmdRenderResult {
    FmdRenderResult {
        diagnostics_json: output.diagnostics_json(),
        extension: output.extension.to_string(),
        format: output.format.as_str().to_string(),
        mime_type: output.mime_type.to_string(),
        source_len: output.source_len,
        bytes: output.bytes,
    }
}

/// Retained books use the same owned result envelope as document rendering.
pub(crate) fn book_pdf_render_result(
    report: crate::book::BookPdfRenderReport,
    source_len: usize,
) -> FmdRenderResult {
    render_result(wasm::book_pdf_output(report, source_len))
}

/// Keep the established one-shot book output format while sharing the exact
/// same bounded rendering findings as the retained book methods.
fn book_pdf_artifact_result(
    report: crate::book::BookPdfRenderReport,
    source_len: usize,
) -> FmdRenderResult {
    let mut result = book_pdf_render_result(report, source_len);
    result.format = "book-pdf".to_string();
    result
}

pub(crate) fn render_error_to_js(err: crate::RenderError) -> JsValue {
    JsValue::from_str(&render_error_message(&err))
}

fn render_error_message(err: &crate::RenderError) -> String {
    if let crate::RenderError::Pagination(failure) = err {
        // Keep the established string-valued ABI. Hosts admit this bounded
        // structured contract without trying to parse a human error message.
        let mut out = String::from("{\"code\":\"");
        push_json_escaped(&mut out, &err.code().to_ascii_uppercase());
        out.push_str("\",\"message\":\"");
        // Even six-byte JSON escapes stay below the host's 4096-byte limit.
        let message: String = err.to_string().chars().take(512).collect();
        push_json_escaped(&mut out, &message);
        out.push_str("\",\"reason\":\"");
        push_json_escaped(&mut out, failure.code());
        out.push_str("\"}");
        out
    } else {
        err.to_string()
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    #![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

    use super::{parse_epoch_u64, render_error_message, split_nonempty_image_assets};

    #[test]
    fn pagination_errors_keep_typed_codes_in_the_existing_string_abi() {
        let err = crate::RenderError::Pagination(crate::PdfPaginationFailure::InvalidPlan(
            "unknown \"block\"\n",
        ));
        assert_eq!(
            render_error_message(&err),
            "{\"code\":\"PAGINATION_INVALID_PLAN\",\"message\":\"strict PDF pagination failed: \
             PDF pagination plan was rejected: unknown \\\"block\\\"\\n\",\"reason\":\"invalid_plan\"}"
        );
        let ordinary = crate::RenderError::InvalidInput("unchanged".into());
        assert_eq!(render_error_message(&ordinary), ordinary.to_string());
    }

    #[test]
    fn split_nonempty_image_assets_validates_parallel_arrays_without_js_values() {
        let destinations = vec![
            String::new(),
            "a.png".to_string(),
            "   ".to_string(),
            "b.png".to_string(),
        ];
        let flat = b"abcde".to_vec();
        let assets = split_nonempty_image_assets(&destinations, &flat, &[0, 2, 0, 3])
            .expect("valid image assets");

        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0], ("a.png", &b"ab"[..]));
        assert_eq!(assets[1], ("b.png", &b"cde"[..]));

        let mismatch = split_nonempty_image_assets(&destinations[..1], &flat, &[0, 2]);
        assert_eq!(
            mismatch.unwrap_err(),
            "image_destinations and image_bytes_lengths must have the same length"
        );

        let short = split_nonempty_image_assets(&destinations[..1], &flat[..1], &[2]);
        assert_eq!(
            short.unwrap_err(),
            "flattened image bytes are shorter than declared"
        );

        let long = split_nonempty_image_assets(&destinations[..1], &flat[..2], &[1]);
        assert_eq!(
            long.unwrap_err(),
            "flattened image bytes are longer than the declared lengths"
        );
    }

    #[test]
    fn parse_epoch_u64_accepts_only_js_safe_non_negative_integer_seconds() {
        assert_eq!(parse_epoch_u64(None).unwrap(), None);
        assert_eq!(parse_epoch_u64(Some(0.0)).unwrap(), Some(0));
        assert_eq!(
            parse_epoch_u64(Some(9_007_199_254_740_991.0)).unwrap(),
            Some(9_007_199_254_740_991)
        );

        assert_eq!(
            parse_epoch_u64(Some(9_007_199_254_740_992.0)).unwrap_err(),
            "metadataEpochSeconds must be <= Number.MAX_SAFE_INTEGER"
        );
        for invalid in [f64::NAN, f64::INFINITY, -1.0, 1.5] {
            assert_eq!(
                parse_epoch_u64(Some(invalid)).unwrap_err(),
                "metadataEpochSeconds must be a finite non-negative integer"
            );
        }
    }
}
