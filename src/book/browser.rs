//! Browser adapter for reusable multi-document rendering.
//!
//! The host selects source files and supplies asset bytes. This adapter never
//! fetches URLs or opens files. A single parsed book supports repeated PDF,
//! EPUB, and HTML-site ZIP exports without parsing the chapters again.

use wasm_bindgen::prelude::*;

#[path = "browser_render_options.rs"]
mod render_options;

#[path = "browser_source_set.rs"]
mod source_set;

#[path = "browser_source_rename.rs"]
mod source_rename;
pub use source_rename::rename_book_source;

#[path = "browser_pdf_report.rs"]
mod pdf_report;

use super::{BookInput, BookParseOptions, BookRenderer, BookWorkspace};
use crate::{DarkModePolicy, FontAssetSlot, FontFamily, RenderError};

/// A parsed book and bounded source capture retained across browser exports.
/// Source edits are transactional and preserve render options and assets.
///
/// Construct with parallel arrays of book-relative paths and Markdown sources
/// in reading order. Call `free()` when the book is no longer needed, as with
/// other wasm-bindgen classes. Render methods return `Uint8Array` payloads:
/// PDF (`application/pdf`), EPUB (`application/epub+zip`), and site ZIP
/// (`application/zip`).
#[wasm_bindgen]
pub struct FmdBook {
    renderer: BookWorkspace,
}

#[wasm_bindgen]
impl FmdBook {
    /// Parse all chapters once, with bounded source bytes and validated paths.
    ///
    /// # Errors
    /// Rejects mismatched arrays, empty books, invalid paths, collisions,
    /// or the source limits enforced by the pure book renderer.
    #[wasm_bindgen(constructor)]
    pub fn new(paths: Vec<String>, sources: Vec<String>) -> Result<FmdBook, JsValue> {
        Self::new_with_profile(paths, sources, None)
    }

    /// Parse already-expanded chapters in the selected source dialect.
    /// Include directives remain literal, as with the original constructor.
    ///
    /// # Errors
    /// Rejects invalid profiles before parsing and the same inputs as `new`.
    #[wasm_bindgen(js_name = newWithProfile)]
    pub fn new_with_profile(
        paths: Vec<String>,
        sources: Vec<String>,
        authoring_profile: Option<String>,
    ) -> Result<FmdBook, JsValue> {
        Self::new_with_source_options(paths, sources, authoring_profile, false)
    }

    /// Parse already-expanded chapters with source-aware typography. Smart
    /// punctuation runs before title/navigation construction, preserving literal
    /// escapes, code, character references and the identity of linked headings.
    /// Source bytes remain unchanged and include directives remain literal.
    ///
    /// # Errors
    /// Rejects invalid profiles before parsing and the same inputs as `new`.
    #[wasm_bindgen(js_name = newWithSourceOptions)]
    pub fn new_with_source_options(
        paths: Vec<String>,
        sources: Vec<String>,
        authoring_profile: Option<String>,
        smart_punctuation: bool,
    ) -> Result<FmdBook, JsValue> {
        let profile = crate::wasm_abi::parse_authoring_profile(authoring_profile.as_deref())
            .map_err(JsValue::from_str)?;
        let inputs = book_inputs(paths, sources).map_err(JsValue::from_str)?;
        let renderer = BookWorkspace::new_with_options(
            &inputs,
            BookParseOptions {
                profile,
                smart_punctuation,
            },
        )
        .map_err(to_js)?;
        Ok(Self { renderer })
    }

    /// Expand includes from the selected chapters and optional include-only
    /// resources, then retain one parsed book for every export format.
    /// Resources never become chapters. The original constructor remains
    /// parse-only so hosts can deliberately supply already expanded source.
    ///
    /// # Errors
    /// Rejects mismatched arrays, invalid or duplicate paths, missing sources,
    /// cycles, selectors, and whole-book source/expansion budgets.
    #[wasm_bindgen(js_name = fromSources)]
    pub fn from_sources(
        paths: Vec<String>,
        sources: Vec<String>,
        include_paths: Vec<String>,
        include_sources: Vec<String>,
    ) -> Result<FmdBook, JsValue> {
        Self::from_sources_profiled(paths, sources, include_paths, include_sources, None)
    }

    /// Select the source dialect before include protection, URL rebasing and
    /// parsing. This preserves CommonMark inline syntax spanning colon lines,
    /// including literal code examples that contain include directives.
    ///
    /// # Errors
    /// Rejects invalid profiles before source construction, and the same
    /// source/expansion/diagnostic failures as `fromSources`.
    #[wasm_bindgen(js_name = fromSourcesProfiled)]
    pub fn from_sources_profiled(
        paths: Vec<String>,
        sources: Vec<String>,
        include_paths: Vec<String>,
        include_sources: Vec<String>,
        authoring_profile: Option<String>,
    ) -> Result<FmdBook, JsValue> {
        Self::from_sources_with_options(
            paths,
            sources,
            include_paths,
            include_sources,
            authoring_profile,
            false,
        )
    }

    /// Expand authorized sources in the selected dialect, then parse the
    /// complete book with source-aware typography. Include-only resources stay
    /// separate from chapters; diagnostics retain expanded-source UTF-8 offsets.
    /// Every export, search index and verification uses this same parsed book.
    ///
    /// # Errors
    /// Rejects the same profile, source, include and budget failures as
    /// `fromSourcesProfiled`, without exposing a partially captured book.
    #[wasm_bindgen(js_name = fromSourcesWithOptions)]
    pub fn from_sources_with_options(
        paths: Vec<String>,
        sources: Vec<String>,
        include_paths: Vec<String>,
        include_sources: Vec<String>,
        authoring_profile: Option<String>,
        smart_punctuation: bool,
    ) -> Result<FmdBook, JsValue> {
        let profile = crate::wasm_abi::parse_authoring_profile(authoring_profile.as_deref())
            .map_err(JsValue::from_str)?;
        let chapters = book_inputs(paths, sources).map_err(JsValue::from_str)?;
        let resources = if include_paths.is_empty() && include_sources.is_empty() {
            Vec::new()
        } else {
            book_inputs(include_paths, include_sources).map_err(JsValue::from_str)?
        };
        let renderer = BookWorkspace::from_sources_with_options(
            &chapters,
            &resources,
            BookParseOptions {
                profile,
                smart_punctuation,
            },
        )
        .map_err(to_js)?;
        Ok(Self { renderer })
    }

    /// Number of chapters, in reading order.
    #[wasm_bindgen(getter, js_name = chapterCount)]
    #[must_use]
    pub fn chapter_count(&self) -> usize {
        self.renderer.book().chapters.len()
    }

    /// Original Markdown size in UTF-8 bytes, excluding logical filenames.
    /// Includes include-only resource bytes when constructed by `fromSources`.
    #[wasm_bindgen(getter, js_name = sourceLength)]
    #[must_use]
    pub fn source_length(&self) -> usize {
        self.renderer.source_length()
    }

    /// Committed source revision, independent of presentation and asset edits.
    #[wasm_bindgen(getter, js_name = sourceRevision)]
    #[must_use]
    pub fn source_revision(&self) -> u32 {
        self.renderer.source_revision()
    }

    /// The typography policy of the currently parsed source capture.
    #[wasm_bindgen(getter, js_name = smartPunctuation)]
    #[must_use]
    pub fn smart_punctuation(&self) -> bool {
        self.renderer.parse_options().smart_punctuation
    }

    /// Complete parser findings for the currently captured chapter revision,
    /// without reparsing or rendering. Returns fmd-book-source-diagnostics-v1
    /// JSON with explicit expanded_chapter UTF-8 coordinates. Original include
    /// source offsets are not implied; assets and presentation do not affect it.
    #[wasm_bindgen(js_name = sourceDiagnostics)]
    #[must_use]
    pub fn source_diagnostics(&self) -> String {
        self.renderer.source_diagnostics().to_json()
    }

    /// Atomically replace selected chapter/include sources at an expected
    /// revision, without recreating the renderer. Ordinary captures reuse
    /// unchanged chapters; smart typography rebuilds all source-owned bindings.
    /// Source membership, reading order and expansion mode remain fixed.
    /// Returns bounded fmd-book-source-update-v1 JSON; an unchanged batch keeps
    /// its revision. Existing render settings and image/font assets survive.
    ///
    /// # Errors
    /// Rejects invalid/stale revisions, mismatched arrays, unknown/duplicate
    /// source keys, source/expansion limits and include failures. The last
    /// successful source capture remains usable after every rejected update.
    #[wasm_bindgen(js_name = updateSources)]
    pub fn update_sources(
        &mut self,
        paths: Vec<String>,
        sources: Vec<String>,
        expected_revision: f64,
    ) -> Result<String, JsValue> {
        let expected = checked_source_revision(expected_revision).map_err(JsValue::from_str)?;
        let updates = book_inputs(paths, sources).map_err(JsValue::from_str)?;
        self.renderer
            .update_sources_at_revision(&updates, expected)
            .map(|report| report.to_json())
            .map_err(to_js)
    }

    /// Replace the complete ordered chapter/include capture at an expected
    /// revision, preserving publishing settings, page defaults and all assets.
    /// Empty include arrays remove the include-only capture; expansion mode
    /// remains fixed. No host files or source text are rewritten. Changed sets
    /// rebuild all chapter bindings; exact normalized no-ops retain the AST.
    /// Returns bounded fmd-book-source-set-v1 JSON.
    ///
    /// # Errors
    /// Invalid/stale revisions, mismatched arrays, source/path/output limits,
    /// and invalid include graphs leave the previous usable book untouched.
    #[wasm_bindgen(js_name = replaceSources)]
    pub fn replace_sources(
        &mut self,
        paths: Vec<String>,
        sources: Vec<String>,
        include_paths: Vec<String>,
        include_sources: Vec<String>,
        expected_revision: f64,
    ) -> Result<String, JsValue> {
        source_set::replace(
            &mut self.renderer,
            paths,
            sources,
            include_paths,
            include_sources,
            expected_revision,
        )
        .map_err(to_js)
    }

    /// Set shared metadata. Absent or blank values restore renderer defaults.
    /// Per-chapter frontmatter language overrides the book's language in HTML
    /// and EPUB. Author metadata is used by the PDF path.
    #[wasm_bindgen(js_name = setMetadata)]
    pub fn set_metadata(
        &mut self,
        title: Option<String>,
        author: Option<String>,
        language: Option<String>,
    ) {
        let options = self.renderer.options_mut();
        options.title = nonblank(title);
        options.author = nonblank(author);
        options.lang = nonblank(language);
    }

    /// Select the Markdown authoring dialect shared by every book export.
    /// `undefined` restores the historical extension-enabled default. A changed
    /// dialect reparses the retained source and diagnostics atomically; selecting
    /// the same dialect reuses cached ASTs. Source revision and assets survive.
    ///
    /// # Errors
    /// Invalid dialects or failed include/diagnostic admission leave the entire
    /// previous usable source capture and renderer settings unchanged.
    #[wasm_bindgen(js_name = setAuthoringProfile)]
    pub fn set_authoring_profile(&mut self, profile: Option<String>) -> Result<(), JsValue> {
        authoring_profile(&mut self.renderer, profile.as_deref()).map_err(to_js)
    }

    /// Atomically enable or disable source-aware punctuation for the retained
    /// book. Rebuilds titles, heading bindings, search and diagnostics together;
    /// unchanged policy reuses the parsed capture. Original source bytes,
    /// source revision, metadata and host assets survive both transitions.
    ///
    /// # Errors
    /// A failed source/include or diagnostic admission leaves the previous
    /// usable book and its typography policy unchanged.
    #[wasm_bindgen(js_name = setSmartPunctuation)]
    pub fn set_smart_punctuation(&mut self, enabled: bool) -> Result<(), JsValue> {
        self.renderer.set_smart_punctuation(enabled).map_err(to_js)
    }

    /// Replace HTML/EPUB CSS. `undefined` restores the built-in stylesheet;
    /// an empty string deliberately requests no stylesheet rules.
    #[wasm_bindgen(js_name = setCustomCss)]
    pub fn set_custom_css(&mut self, css: Option<String>) {
        self.renderer.options_mut().custom_css = css;
    }

    /// Choose the shared font family and HTML dark-mode policy. `auto` follows
    /// the browser's preferred color scheme; `light` or `disabled` emits only
    /// the default light palette. EPUB uses its own or caller-supplied CSS.
    ///
    /// # Errors
    /// Invalid names leave the previous theme unchanged.
    #[wasm_bindgen(js_name = setTheme)]
    pub fn set_theme(&mut self, font: &str, dark_mode: &str) -> Result<(), JsValue> {
        let (font, dark) = theme_settings(font, dark_mode).map_err(JsValue::from_str)?;
        let theme = self
            .renderer
            .options()
            .theme
            .clone()
            .with_font(font)
            .with_dark_mode(dark);
        self.renderer.options_mut().theme = theme;
        Ok(())
    }

    /// Select a built-in shared appearance for all subsequent publications.
    /// Font family, legacy dark-mode policy, page geometry and spacing survive.
    /// `auto` restores the default light/dark palettes after a fixed preset.
    ///
    /// # Errors
    /// Invalid names leave the entire retained book unchanged.
    #[wasm_bindgen(js_name = setAppearance)]
    pub fn set_appearance(&mut self, appearance: &str) -> Result<(), JsValue> {
        let appearance =
            crate::wasm_abi::parse_appearance(Some(appearance)).map_err(JsValue::from_str)?;
        crate::wasm_abi::apply_appearance(self.renderer.options_mut(), appearance);
        Ok(())
    }

    /// Configure table-of-contents generation and PDF running page numbers.
    /// EPUB's required navigation document is generated independently of this
    /// optional in-content table of contents.
    #[wasm_bindgen(js_name = setNavigation)]
    pub fn set_navigation(&mut self, table_of_contents: bool, page_numbers: bool) {
        let options = self.renderer.options_mut();
        options.toc = table_of_contents;
        options.page_numbers = page_numbers;
    }

    /// Set a finite, positive uniform font scale (1.0 means no scaling).
    ///
    /// # Errors
    /// Non-finite, zero, negative, or unrepresentable scales are rejected
    /// without changing the current value.
    #[wasm_bindgen(js_name = setFontScale)]
    pub fn set_font_scale(&mut self, scale: f64) -> Result<(), JsValue> {
        let scale = font_scale(scale).map_err(JsValue::from_str)?;
        self.renderer.options_mut().font_scale = Some(scale);
        Ok(())
    }

    /// Set the opt-in body baseline spacing in points. Zero disables it;
    /// positive spacings must be finite values from 1 through 144 points.
    /// Paper overrides preserve this setting, including archival exports.
    ///
    /// # Errors
    /// Invalid or page-fitting-incompatible settings leave the retained book
    /// unchanged. This additive method does not alter earlier setter arities.
    #[wasm_bindgen(js_name = setBaselineGridPt)]
    pub fn set_baseline_grid_pt(&mut self, points: f64) -> Result<(), JsValue> {
        render_options::set_baseline_grid(self.renderer.options_mut(), points).map_err(to_js)
    }

    /// Replace detailed PDF layout, typography, metadata epoch and running
    /// bands as one transaction. Absent fields reset this profile to defaults;
    /// title, author, theme, assets, source and navigation enablement survive.
    /// Typography tokens use the single-document contract. Running templates
    /// are header left/center/right followed by footer left/center/right.
    /// Geometry and template validity that depends on it are checked at render.
    /// The TOC depth also applies to subsequent HTML table-of-contents output.
    ///
    /// # Errors
    /// Invalid tokens, sizes, integers or band sizes leave every setting intact.
    #[allow(clippy::too_many_arguments)]
    #[wasm_bindgen(js_name = setPdfOptions)]
    pub fn set_pdf_options(
        &mut self,
        typography: Option<String>,
        base_font_size: Option<f64>,
        heading_scale: Option<f64>,
        table_font_size: Option<f64>,
        toc_depth: Option<f64>,
        fit_to_pages: Option<f64>,
        code_line_numbers: bool,
        metadata_epoch_seconds: Option<f64>,
        running_slots: Vec<String>,
        header_rule: bool,
        footer_rule: bool,
        skip_first_page: bool,
    ) -> Result<(), JsValue> {
        let settings = render_options::PdfSettings::new(
            typography.as_deref(),
            base_font_size,
            heading_scale,
            table_font_size,
            toc_depth,
            fit_to_pages,
            code_line_numbers,
            metadata_epoch_seconds,
            running_slots,
            header_rule,
            footer_rule,
            skip_first_page,
        )
        .and_then(|settings| settings.with_grid(self.renderer.options().theme.page.baseline_grid))
        .map_err(to_js)?;
        settings.apply(self.renderer.options_mut());
        Ok(())
    }

    /// Replace the PDF settings profile, including optional running logos, as
    /// one transaction. Image keys refer to assets supplied with `setImage`.
    /// The original `setPdfOptions` ABI still resets to text-only bands.
    ///
    /// # Errors
    /// Invalid image references, position codes, heights or other settings leave
    /// the entire retained profile unchanged. Payload decoding occurs at render.
    #[allow(clippy::too_many_arguments)]
    #[wasm_bindgen(js_name = setPdfOptionsWithRunningImages)]
    pub fn set_pdf_options_with_running_images(
        &mut self,
        typography: Option<String>,
        base_font_size: Option<f64>,
        heading_scale: Option<f64>,
        table_font_size: Option<f64>,
        toc_depth: Option<f64>,
        fit_to_pages: Option<f64>,
        code_line_numbers: bool,
        metadata_epoch_seconds: Option<f64>,
        running_slots: Vec<String>,
        header_rule: bool,
        footer_rule: bool,
        skip_first_page: bool,
        image_destinations: Vec<String>,
        image_positions: Vec<u32>,
        image_heights: Vec<u32>,
    ) -> Result<(), JsValue> {
        let settings = render_options::PdfSettings::new(
            typography.as_deref(),
            base_font_size,
            heading_scale,
            table_font_size,
            toc_depth,
            fit_to_pages,
            code_line_numbers,
            metadata_epoch_seconds,
            running_slots,
            header_rule,
            footer_rule,
            skip_first_page,
        )
        .and_then(|settings| {
            settings.with_running_images(image_destinations, image_positions, image_heights)
        })
        .and_then(|settings| settings.with_grid(self.renderer.options().theme.page.baseline_grid))
        .map_err(to_js)?;
        settings.apply(self.renderer.options_mut());
        Ok(())
    }

    /// Select the HTML site's embedded font container; EPUB still uses its
    /// publication-local TrueType package. Does not change PDF or source state.
    ///
    /// # Errors
    /// Unknown formats leave the last valid format unchanged.
    #[wasm_bindgen(js_name = setHtmlFontFormat)]
    pub fn set_html_font_format(&mut self, format: &str) -> Result<(), JsValue> {
        let format = crate::HtmlFontFormat::parse(format)
            .ok_or_else(|| JsValue::from_str("htmlFontFormat must be ttf, woff1, or woff2"))?;
        self.renderer.options_mut().html_font_format = format;
        Ok(())
    }

    /// Select compact subsets or complete fonts for HTML and EPUB exports.
    /// PDF font subsetting and the source revision remain unchanged.
    ///
    /// # Errors
    /// Invalid policies leave the last valid policy unchanged.
    #[wasm_bindgen(js_name = setFontEmbedding)]
    pub fn set_font_embedding(&mut self, policy: &str) -> Result<(), JsValue> {
        let policy = crate::FontEmbedding::parse(policy)
            .ok_or_else(|| JsValue::from_str("fontEmbedding must be subset or full"))?;
        self.renderer.options_mut().font_embedding = policy;
        Ok(())
    }

    /// Add or replace one image keyed by its book-relative destination.
    /// For `guide/start.md` containing `figure.svg`, supply
    /// `guide/figure.svg`. Different chapters may use the same basename.
    ///
    /// # Errors
    /// Rejects invalid keys and image budgets. No partial replacement occurs
    /// when validation fails. The core does not fetch missing images.
    #[wasm_bindgen(js_name = setImage)]
    pub fn set_image(&mut self, destination: &str, bytes: Vec<u8>) -> Result<(), JsValue> {
        self.renderer.set_image(destination, bytes).map_err(to_js)
    }

    /// Supply a validated font for one shared PDF/HTML renderer slot. EPUB
    /// font styling remains controlled by its stylesheet.
    ///
    /// # Errors
    /// Unknown slots or unsupported font bytes leave the existing slot intact.
    #[wasm_bindgen(js_name = setFont)]
    pub fn set_font(&mut self, slot: &str, bytes: Vec<u8>) -> Result<(), JsValue> {
        let slot = font_slot(slot).map_err(JsValue::from_str)?;
        self.renderer
            .options_mut()
            .font_assets
            .set_slot(slot, bytes)
            .map_err(to_js)
    }

    /// Pin a variable font's CSS weight in the range 1 through 1000.
    /// Static fonts ignore the weight pin.
    ///
    /// # Errors
    /// Unknown slots or out-of-range weights do not mutate the font settings.
    #[wasm_bindgen(js_name = setFontWeight)]
    pub fn set_font_weight(&mut self, slot: &str, weight: u32) -> Result<(), JsValue> {
        let slot = font_slot(slot).map_err(JsValue::from_str)?;
        let weight = u16::try_from(weight)
            .map_err(|_| JsValue::from_str("font weight must be in 1..=1000"))?;
        self.renderer
            .options_mut()
            .font_assets
            .set_slot_weight(slot, weight)
            .map_err(to_js)
    }

    /// Export a continuous PDF with isolated citations and chapter assets.
    ///
    /// # Errors
    /// Returns asset validation or PDF rendering failures as JavaScript errors.
    #[wasm_bindgen(js_name = renderPdf)]
    pub fn render_pdf(&self) -> Result<Vec<u8>, JsValue> {
        self.renderer.render_pdf().map_err(to_js)
    }

    /// Render the retained book with export-local paper geometry in points:
    /// width, height, top, right, bottom, left. An empty vector uses the stored
    /// theme. No chapter is reparsed and no retained option or asset is changed,
    /// including when validation or rendering fails. The ordinary book pipeline
    /// still binds chapter links, isolates citations, and resolves image paths.
    ///
    /// # Errors
    /// Rejects invalid geometry using the single-document browser policy, or
    /// returns book, asset-budget, and PDF rendering errors.
    #[wasm_bindgen(js_name = renderPdfWithPage)]
    pub fn render_pdf_with_page(&self, page_geometry: Vec<f64>) -> Result<Vec<u8>, JsValue> {
        render_pdf_with_geometry(&self.renderer, &page_geometry).map_err(to_js)
    }

    /// Export a multi-chapter EPUB with ordered spine and packaged images.
    ///
    /// # Errors
    /// Returns asset validation or EPUB rendering failures as JavaScript errors.
    #[wasm_bindgen(js_name = renderEpub)]
    pub fn render_epub(&self) -> Result<Vec<u8>, JsValue> {
        self.renderer.render_epub().map_err(to_js)
    }

    /// Export an HTML-site ZIP with navigation and chapter-addressed search.
    ///
    /// # Errors
    /// Returns path, resource-budget, or HTML rendering failures.
    #[wasm_bindgen(js_name = renderSite)]
    pub fn render_site(&self) -> Result<Vec<u8>, JsValue> {
        self.renderer.render_site().map_err(to_js)
    }

    /// Render one chapter and the complete navigation map, without rendering
    /// or compressing a full site. Returns fmd-book-chapter-preview-v1 JSON.
    ///
    /// # Errors
    /// Rejects lossy JavaScript indexes, invalid assets and preview budgets.
    #[wasm_bindgen(js_name = renderChapterPreview)]
    pub fn render_chapter_preview(&self, selected: f64) -> Result<Vec<u8>, JsValue> {
        let index =
            chapter_preview_index(selected, self.chapter_count()).map_err(JsValue::from_str)?;
        self.renderer.render_chapter_preview(index).map_err(to_js)
    }

    /// Full reader-visible index of the retained, expanded book, with the same
    /// chapter and fragment destinations as its HTML-site export.
    ///
    /// # Errors
    /// Rejects invalid books and the native search entry/byte budgets.
    #[wasm_bindgen(js_name = searchIndex)]
    pub fn search_index(&self) -> Result<String, JsValue> {
        self.renderer.search_index_json().map_err(to_js)
    }

    /// Check local HTML navigation on the retained, expanded book. Returns
    /// fmd-book-link-report-v1 JSON without rendering pages or inspecting assets.
    /// External URLs and non-chapter downloads are counted, not verified.
    ///
    /// # Errors
    /// Rejects invalid books or validation/report budget overruns.
    #[wasm_bindgen(js_name = validateLinks)]
    pub fn validate_links(&self) -> Result<String, JsValue> {
        self.renderer
            .validate_links_with_sources()
            .map(|report| report.to_json())
            .map_err(to_js)
    }
}

// Keep rejection paths independent of JsValue so native tests can exercise
// the same transaction boundary without invoking a browser-only error import.
fn render_pdf_with_geometry(renderer: &BookRenderer, geometry: &[f64]) -> crate::Result<Vec<u8>> {
    let page = crate::PageStyle::from_browser_geometry(geometry)
        .map_err(|message| RenderError::InvalidInput(message.to_string()))?;
    let Some(mut page) = page else {
        return renderer.render_pdf();
    };
    let mut options = renderer.options().pdf_options();
    page.baseline_grid = options.theme.page.baseline_grid;
    options.theme.page = page;
    super::render_book_pdf(renderer.book(), &options)
}

fn to_js(error: RenderError) -> JsValue {
    crate::wasm_abi::render_error_to_js(error)
}

fn book_inputs(paths: Vec<String>, sources: Vec<String>) -> Result<Vec<BookInput>, &'static str> {
    if paths.len() != sources.len() {
        return Err("book paths and source arrays must have equal lengths");
    }
    if paths.is_empty() || paths.len() > 4096 {
        return Err("expected between 1 and 4096 book chapters");
    }
    Ok(paths
        .into_iter()
        .zip(sources)
        .map(|(path, source)| BookInput { path, source })
        .collect())
}

// Accept f64 at the raw JS boundary: a u32 ABI parameter would silently wrap
// fractions/out-of-range numbers before the optimistic revision check sees them.
fn checked_source_revision(value: f64) -> Result<u32, &'static str> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) || value.fract() != 0.0 {
        return Err("expected source revision must be an integer in 0..=4294967295");
    }
    Ok(value as u32)
}

// Preserve fractional/negative/out-of-range values until admission. A u32
// ABI argument would otherwise coerce them before this check could reject.
fn chapter_preview_index(value: f64, count: usize) -> Result<usize, &'static str> {
    if !value.is_finite() || value < 0.0 || value >= count as f64 || value.fract() != 0.0 {
        return Err("chapter preview index must be an integer within this book");
    }
    Ok(value as usize)
}

fn nonblank(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn theme_settings(
    font: &str,
    dark_mode: &str,
) -> Result<(FontFamily, DarkModePolicy), &'static str> {
    let font = FontFamily::parse(font).ok_or("unknown font family; use sans or serif")?;
    let dark = match dark_mode.trim().to_ascii_lowercase().as_str() {
        "auto" | "system" => DarkModePolicy::Auto,
        "light" | "disabled" => DarkModePolicy::Disabled,
        _ => return Err("unknown dark mode; use auto, light, or disabled"),
    };
    Ok((font, dark))
}

fn font_slot(slot: &str) -> Result<FontAssetSlot, &'static str> {
    FontAssetSlot::parse(slot).ok_or(
        "unknown font slot; use body-regular, body-bold, body-italic, body-bold-italic, or mono-regular",
    )
}

fn font_scale(scale: f64) -> Result<f32, &'static str> {
    let narrowed = scale as f32;
    if !scale.is_finite() || !narrowed.is_finite() || narrowed <= 0.0 {
        return Err("font scale must be finite, positive, and representable as f32");
    }
    Ok(narrowed)
}

// Validate before mutation so invalid direct ABI calls preserve retained state.
fn authoring_profile(workspace: &mut BookWorkspace, value: Option<&str>) -> crate::Result<()> {
    let profile = crate::wasm_abi::parse_authoring_profile(value)
        .map_err(|message| RenderError::InvalidInput(message.into()))?;
    workspace.set_authoring_profile(profile)
}

#[cfg(test)]
#[path = "browser_source_options_tests.rs"]
mod source_options_tests;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn full_font_selection_changes_html_epub_and_preserves_pdf_and_source() {
        let source = "# Typography\n\noffice AVATAR z\u{301}\u{307}.\n";
        let mut book = FmdBook::new(vec!["one.md".into()], vec![source.into()]).unwrap();
        book.set_font(
            "body-regular",
            include_bytes!("../../tests/fixtures/fonts/source-sans-3/SourceSans3-Regular.otf")
                .to_vec(),
        )
        .unwrap();
        let revision = book.source_revision();
        let source_length = book.source_length();
        let compact_site = book.render_site().unwrap();
        let compact_epub = book.render_epub().unwrap();
        let pdf = book.render_pdf().unwrap();
        book.set_font_embedding("full").unwrap();
        let full_site = book.render_site().unwrap();
        let full_epub = book.render_epub().unwrap();
        assert_ne!(full_site, compact_site);
        assert_ne!(full_epub, compact_epub);
        assert_eq!(book.render_pdf().unwrap(), pdf);
        assert_eq!(book.source_revision(), revision);
        assert_eq!(book.source_length(), source_length);
        book.set_font_embedding("subset").unwrap();
        assert_eq!(book.render_site().unwrap(), compact_site);
        assert_eq!(book.render_epub().unwrap(), compact_epub);
        book.set_font_embedding("full").unwrap();
        assert_eq!(book.render_site().unwrap(), full_site);
        assert_eq!(book.render_epub().unwrap(), full_epub);
    }

    #[test]
    fn source_revisions_reject_lossy_javascript_numeric_narrowing() {
        assert_eq!(checked_source_revision(0.0), Ok(0));
        assert_eq!(checked_source_revision(f64::from(u32::MAX)), Ok(u32::MAX));
        for value in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            0.5,
            4_294_967_296.0,
        ] {
            assert!(checked_source_revision(value).is_err());
        }
    }

    #[test]
    fn chapter_preview_indexes_are_checked_before_abi_narrowing() {
        assert_eq!(chapter_preview_index(0.0, 2), Ok(0));
        assert_eq!(chapter_preview_index(4095.0, 4096), Ok(4095));
        for value in [f64::NAN, f64::INFINITY, -1.0, 0.5, 2.0, 4_294_967_296.0] {
            assert!(chapter_preview_index(value, 2).is_err());
        }
        assert!(chapter_preview_index(0.0, 0).is_err());
    }

    fn paper_book() -> BookRenderer {
        let mut renderer = BookRenderer::new(&[
            BookInput {
                path: "guide/one.md".into(),
                source: "# One\n\n[Next](../two.md#two) and a citation[^1].\n\n[^1]: First note.\n".into(),
            },
            BookInput {
                path: "two.md".into(),
                source: "# Two\n\n[Back](guide/one.md#one) and another[^1].\n\n| Name | Value |\n| --- | --- |\n| Alpha | Beta |\n\n[^1]: Second note.\n".into(),
            },
        ])
        .unwrap();
        let options = renderer.options_mut();
        options.metadata_epoch_seconds = Some(0);
        options.title = Some("Paper and navigation".into());
        options.author = Some("Book host".into());
        options.toc = true;
        options.page_numbers = true;
        renderer
    }

    #[test]
    fn book_empty_and_explicit_default_geometry_preserve_pdf_bytes() {
        let renderer = paper_book();
        let before = renderer.render_pdf().unwrap();
        assert_eq!(render_pdf_with_geometry(&renderer, &[]).unwrap(), before);
        assert_eq!(
            render_pdf_with_geometry(&renderer, &[612.0, 792.0, 72.0, 72.0, 72.0, 72.0]).unwrap(),
            before,
        );
    }

    #[test]
    fn book_paper_override_uses_native_layout_without_changing_retained_state() {
        let renderer = paper_book();
        let original_page = renderer.options().theme.page;
        let original_source_length = renderer.source_length();
        let before = renderer.render_pdf().unwrap();
        for geometry in [
            [720.0, 540.0, 18.0, 24.0, 30.0, 36.0],
            [540.0, 720.0, 36.0, 30.0, 24.0, 18.0],
        ] {
            let actual = render_pdf_with_geometry(&renderer, &geometry).unwrap();
            let mut expected_options = renderer.options().pdf_options();
            expected_options.theme.page = crate::PageStyle::from_browser_geometry(&geometry)
                .unwrap()
                .unwrap();
            let expected =
                crate::book::render_book_pdf(renderer.book(), &expected_options).unwrap();
            assert_eq!(actual, expected);
            assert_eq!(
                actual,
                render_pdf_with_geometry(&renderer, &geometry).unwrap()
            );
            assert!(
                String::from_utf8_lossy(&actual)
                    .contains(&format!("/MediaBox [0 0 {} {}]", geometry[0], geometry[1],))
            );
            assert_eq!(renderer.options().theme.page, original_page);
            assert_eq!(renderer.source_length(), original_source_length);
            assert_eq!(renderer.book().chapters.len(), 2);
        }
        assert_eq!(renderer.render_pdf().unwrap(), before);
    }

    #[test]
    fn book_bad_geometry_is_rejected_without_poisoning_later_exports() {
        let renderer = paper_book();
        let before = renderer.render_pdf().unwrap();
        for geometry in [
            vec![612.0],
            vec![f64::NAN, 792.0, 72.0, 72.0, 72.0, 72.0],
            vec![612.0, 792.0, 72.0, 270.000001, 72.0, 270.0],
            vec![14_401.0, 792.0, 72.0, 72.0, 72.0, 72.0],
        ] {
            assert!(matches!(
                render_pdf_with_geometry(&renderer, &geometry),
                Err(RenderError::InvalidInput(_)),
            ));
        }
        assert_eq!(renderer.render_pdf().unwrap(), before);
    }

    #[test]
    fn input_arrays_preserve_order_and_reject_mismatches() {
        let inputs = book_inputs(
            vec!["z.md".into(), "a.md".into()],
            vec!["# Z".into(), "# A".into()],
        )
        .unwrap();
        assert_eq!(inputs[0].path, "z.md");
        assert_eq!(inputs[1].source, "# A");
        assert!(book_inputs(vec!["one.md".into()], vec![]).is_err());
        assert!(book_inputs(vec![], vec![]).is_err());
    }

    #[test]
    fn scales_reject_nan_infinity_and_narrowing_overflow_or_underflow() {
        assert_eq!(font_scale(1.125), Ok(1.125));
        for value in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            0.0,
            f64::MAX,
            f64::MIN_POSITIVE,
        ] {
            assert!(font_scale(value).is_err(), "accepted {value}");
        }
    }

    #[test]
    fn metadata_preserves_nonblank_values_verbatim() {
        assert_eq!(nonblank(None), None);
        assert_eq!(nonblank(Some(" \t".into())), None);
        assert_eq!(
            nonblank(Some("  A title  ".into())),
            Some("  A title  ".into())
        );
        assert!(font_slot("body-regular").is_ok());
        assert!(font_slot("missing").is_err());
    }

    #[test]
    fn theme_names_map_only_to_supported_policies() {
        assert_eq!(
            theme_settings("sans", "auto").unwrap().1,
            DarkModePolicy::Auto
        );
        assert_eq!(
            theme_settings("serif", "light").unwrap().1,
            DarkModePolicy::Disabled
        );
        assert!(theme_settings("missing", "auto").is_err());
        assert!(theme_settings("sans", "missing").is_err());
    }
    #[test]
    fn authoring_profiles_survive_source_edits_and_all_book_exports() {
        let source = "# Dialect\n\nTerm\n: Definition with **emphasis**.\n";
        let mut book = FmdBook::new(vec!["one.md".into()], vec![source.into()]).unwrap();
        let ordinary_site = book.render_site().unwrap();
        let ordinary_epub = book.render_epub().unwrap();
        let ordinary_pdf = book.render_pdf().unwrap();
        book.set_authoring_profile(Some("gfm-plus".into())).unwrap();
        assert_eq!(book.render_site().unwrap(), ordinary_site);
        assert_eq!(book.render_epub().unwrap(), ordinary_epub);
        assert_eq!(book.render_pdf().unwrap(), ordinary_pdf);
        book.set_authoring_profile(Some("commonmark-gfm".into()))
            .unwrap();
        assert_ne!(book.render_site().unwrap(), ordinary_site);
        assert_ne!(book.render_epub().unwrap(), ordinary_epub);
        assert_ne!(book.render_pdf().unwrap(), ordinary_pdf);
        let preview = String::from_utf8(book.render_chapter_preview(0.0).unwrap()).unwrap();
        assert!(!preview.contains("<dl>"));
        assert!(preview.contains("Definition with"));
        assert_eq!(book.source_revision(), 0);
        book.update_sources(
            vec!["one.md".into()],
            vec![format!("{source}\nChanged.")],
            0.0,
        )
        .unwrap();
        assert_eq!(book.source_revision(), 1);
        assert_eq!(
            book.renderer.options().profile,
            Some(crate::Profile::CommonMarkGfm)
        );
        assert!(
            !String::from_utf8(book.render_chapter_preview(0.0).unwrap())
                .unwrap()
                .contains("<dl>")
        );
        book.set_authoring_profile(None).unwrap();
        assert_eq!(book.source_revision(), 1);
        assert!(
            String::from_utf8(book.render_chapter_preview(0.0).unwrap())
                .unwrap()
                .contains("<dl>")
        );
    }

    #[test]
    fn invalid_authoring_profiles_leave_retained_options_unchanged() {
        let mut workspace = BookWorkspace::new(&[BookInput {
            path: "one.md".into(),
            source: "# One".into(),
        }])
        .unwrap();
        authoring_profile(&mut workspace, Some("commonmark-gfm")).unwrap();
        for value in ["", " ", "gfm", "CommonMark-GFM", " gfm-plus "] {
            assert!(authoring_profile(&mut workspace, Some(value)).is_err());
            assert_eq!(
                workspace.options().profile,
                Some(crate::Profile::CommonMarkGfm)
            );
        }
        authoring_profile(&mut workspace, None).unwrap();
        assert_eq!(workspace.options().profile, None);
    }
}
