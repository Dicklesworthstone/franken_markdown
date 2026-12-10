//! Browser/WASM-facing render API over the dependency-free core.
//!
//! This module intentionally does not depend on `wasm-bindgen`, JavaScript
//! glue, filesystem access, process environment, threads, or any native runtime
//! feature. It is the stable Rust-side contract that a future package generator
//! or hand-written host shim can expose to JS/TS without changing parser,
//! theme, HTML, or PDF behavior.

use crate::{
    DarkModePolicy, DiagnosticSeverity, FontAssetSlot, FontAssets, FontFamily, HtmlFontFormat,
    HtmlOptions, PdfASettings, PdfEmitOptions, PdfImageAsset, PdfOptions, RenderError, Result,
    Theme, parse_markdown_spanned_with_profile, render_html_document,
    render_pdf_document_with_diagnostics,
};

mod source_metadata;
pub use source_metadata::{WasmSourceMetadata, source_metadata};

/// Inspect a bounded TTC/OTC header using the same extractor as native hosts.
/// Standalone fonts are rejected; individual faces are validated on extraction.
pub use crate::text::collection_face_count as font_collection_face_count;
/// Extract an owned, standalone SFNT face for any existing browser font slot.
/// Input bytes remain unchanged; shared tables, offsets and checksums are handled
/// by the dependency-free font core. Errors retain their typed collection context.
pub use crate::text::extract_collection_face as extract_font_collection_face;

/// Output kind requested by a browser/WASM caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WasmOutputFormat {
    /// Complete self-contained HTML document bytes.
    Html,
    /// Deterministic PDF bytes.
    Pdf,
}

impl WasmOutputFormat {
    /// MIME type suitable for browser Blob creation.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Html => "text/html; charset=utf-8",
            Self::Pdf => "application/pdf",
        }
    }

    /// Default file extension without a leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Pdf => "pdf",
        }
    }

    /// Stable JSON/config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Pdf => "pdf",
        }
    }
}

/// Render options that are safe to pass from a browser/WASM host.
#[derive(Debug, Clone, Default)]
pub struct WasmRenderOptions {
    /// Shared theme, including font family, dark-mode policy, spacing, colors,
    /// and page contract.
    pub theme: Theme,
    /// Apply the shared theme's literal leading and table-cell padding to PDF.
    /// Disabled by default; see [`crate::PdfOptions::use_theme_spacing`].
    pub use_theme_spacing: bool,
    /// Optional PDF-only override of the shared leading token (`1..=4`).
    /// Used when `use_theme_spacing` is enabled; HTML retains the shared theme.
    pub pdf_line_height: Option<f32>,
    /// Optional PDF-only horizontal cell padding override (`0..=8` em per side).
    pub pdf_table_cell_padding_x_em: Option<f32>,
    /// Optional PDF-only vertical cell padding override (`0..=8` em per side).
    pub pdf_table_cell_padding_y_em: Option<f32>,
    /// Optional document title.
    pub title: Option<String>,
    /// Optional publication author metadata for HTML, PDF, and EPUB.
    pub author: Option<String>,
    /// Optional UTC Unix timestamp for deterministic PDF metadata.
    pub metadata_epoch_seconds: Option<u64>,
    /// Optional complete stylesheet replacement for HTML output.
    pub custom_css: Option<String>,
    /// Pass raw HTML through instead of escaping it. Keep false for untrusted
    /// browser/editor input.
    pub allow_raw_html: bool,
    /// Render muted line numbers in fenced code blocks for PDF output.
    pub code_line_numbers: bool,
    /// Render running page numbers in the bottom margin of PDF pages.
    pub page_numbers: bool,
    /// Link PDF note numbers back to their first citation. Disabled by default.
    pub footnote_backlinks: bool,
    /// Continue long text PDF notes across page feet. Default false.
    /// Supports optimal/strict pagination and baseline grids; exact planning
    /// uses the fixed note policy and prose split minima in
    /// [`crate::PdfOptions::split_footnotes`].
    pub split_footnotes: bool,
    /// Opt-in running header/footer chrome for PDF output; see
    /// [`crate::PdfRunningContent`]. Default draws nothing.
    pub running: crate::PdfRunningContent,
    /// Optional base body size override in points; see [`crate::PdfOptions`].
    pub base_font_size: Option<f32>,
    /// Optional uniform typographic scale multiplier (e.g. 1.125 = 112.5% / Large).
    pub font_scale: Option<f32>,
    /// Optional per-step heading ratio; see [`crate::PdfOptions`].
    pub heading_scale: Option<f32>,
    /// [`crate::PdfOptions::h1_scale`]: H1 size as a multiple of the body size.
    pub h1_scale: Option<f32>,
    /// Optional nominal table size override in points; see [`crate::PdfOptions`].
    pub table_font_size: Option<f32>,
    /// Caller-provided image bytes keyed by Markdown image destination.
    ///
    /// Browser hosts pass explicit bytes. The core never fetches URLs and never
    /// reads the filesystem.
    pub pdf_image_assets: Vec<PdfImageAsset>,
    /// Caller-provided font bytes. Missing slots use bundled deterministic
    /// fallback fonts.
    pub font_assets: FontAssets,
    /// Document language tag (e.g. "en", "de", "fr", "es", "nl").
    pub lang: Option<String>,
    /// Markdown authoring profile (e.g. CommonMark/GFM default vs GFM-plus).
    pub profile: Option<crate::Profile>,
    /// Apply source-aware smart punctuation before layout. Disabled by default;
    /// escaped punctuation, character references, code and destinations stay literal.
    pub smart_punctuation: bool,
    /// Generate a table of contents.
    pub toc: bool,
    /// Maximum heading depth for table of contents (e.g. 1..=6).
    pub toc_depth: Option<u8>,
    /// Optional target page count budget for PDF adaptive page fitting.
    pub fit_to_pages: Option<usize>,
    /// Opt-in microtypography for justified PDF body paragraphs (bead 544o):
    /// optical-margin protrusion. DISABLED by default; default output stays
    /// byte-identical.
    pub microtype: crate::layout::MicrotypeOptions,
    /// Opt-in typography/pagination switches, the same as the CLI's
    /// `--typography-homogeneous`, `--typography-antiriver`,
    /// `--typography-pareto` and `--pdf-optimal-pagination`.
    pub gradual_demerits: bool,
    pub river_penalty: bool,
    /// [`crate::PdfOptions::ragged_right`] (typography token `ragged-right`).
    pub ragged_right: bool,
    pub pareto_line_breaking: bool,
    pub optimal_pagination: bool,
    /// Require exact PDF page breaking; implies optimal pagination and refuses
    /// a render if the final measured page plan cannot be honored.
    pub strict_pagination: bool,
    /// Container for HTML font subsets (WOFF1 by default).
    pub html_font_format: HtmlFontFormat,
    /// HTML font programs: compact subsets (default) or complete source fonts.
    pub font_embedding: crate::FontEmbedding,
}

impl WasmRenderOptions {
    /// Default sans-serif browser/WASM options.
    #[must_use]
    pub fn sans() -> Self {
        Self::default()
    }

    /// Serif browser/WASM options for long-form reading.
    #[must_use]
    pub fn serif() -> Self {
        Self {
            theme: Theme::serif(),
            ..Self::default()
        }
    }

    /// Return a copy with an opt-in PDF body baseline grid. Zero disables it;
    /// positive spacings must be finite values from 1 through 144 points.
    /// Grid geometry is shared by single-document and book PDF rendering.
    ///
    /// # Errors
    /// Returns the core typed validation error for an invalid spacing.
    pub fn with_baseline_grid_pt(mut self, points: f64) -> crate::Result<Self> {
        self.theme.page.baseline_grid = if points == 0.0 {
            None
        } else {
            Some(crate::BaselineGrid::from_points(points)?)
        };
        Ok(self)
    }

    /// Return a copy with the given authoring profile.
    #[must_use]
    pub fn with_profile(mut self, profile: crate::Profile) -> Self {
        self.profile = Some(profile);
        self
    }

    /// Return a copy with table of contents generation enabled or disabled.
    #[must_use]
    pub fn with_toc(mut self, toc: bool) -> Self {
        self.toc = toc;
        self
    }

    /// Return a copy with a maximum table of contents heading depth.
    #[must_use]
    pub fn with_toc_depth(mut self, depth: u8) -> Self {
        self.toc_depth = Some(depth);
        self
    }

    /// Return a copy with microtypography protrusion enabled or disabled
    /// (PDF path only; justified body paragraphs).
    #[must_use]
    pub fn with_microtype_protrusion(mut self, enabled: bool) -> Self {
        self.microtype = if enabled {
            crate::layout::MicrotypeOptions::CONSERVATIVE
        } else {
            crate::layout::MicrotypeOptions::DISABLED
        };
        self
    }

    /// Return a copy with the document language tag set.
    #[must_use]
    pub fn with_lang(mut self, lang: impl Into<String>) -> Self {
        self.lang = Some(lang.into());
        self
    }

    /// Return a copy with the body font set from the stable config spelling.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] for unknown font names.
    pub fn with_font_name(mut self, font: &str) -> Result<Self> {
        let parsed = FontFamily::parse(font).ok_or_else(|| {
            RenderError::InvalidInput(format!("unknown font '{font}'; use 'sans' or 'serif'"))
        })?;
        self.theme = self.theme.with_font(parsed);
        Ok(self)
    }

    /// Return a copy with dark-mode CSS enabled or disabled.
    #[must_use]
    pub fn with_dark_mode(mut self, dark_mode: DarkModePolicy) -> Self {
        self.theme = self.theme.with_dark_mode(dark_mode);
        self
    }

    /// Return a copy with a custom stylesheet provided as UTF-8 bytes.
    ///
    /// Browser hosts commonly move assets as bytes. Accepting bytes here avoids
    /// imposing a JavaScript string conversion on the host while still keeping
    /// the renderer core dependency-free.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] when the bytes are not valid UTF-8.
    pub fn with_custom_css_bytes(mut self, css: &[u8]) -> Result<Self> {
        let css = std::str::from_utf8(css)
            .map_err(|_| RenderError::InvalidInput("custom CSS must be UTF-8".to_string()))?;
        self.custom_css = Some(css.to_string());
        Ok(self)
    }

    /// Return a copy with one supplied font asset appended/replaced.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] for malformed slot names or font
    /// bytes that the clean-room TrueType/CFF1 OpenType reader cannot validate.
    pub fn with_font_asset_bytes(
        mut self,
        slot: FontAssetSlot,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<Self> {
        self.font_assets.set_slot(slot, bytes)?;
        Ok(self)
    }

    /// Return a copy with one supplied font asset, using stable slot spelling.
    ///
    /// Valid slots are `body-regular`, `body-bold`, `body-italic`,
    /// `body-bold-italic`, and `mono-regular`.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] for unknown slots or malformed font
    /// bytes.
    pub fn with_font_asset_name(self, slot: &str, bytes: impl Into<Vec<u8>>) -> Result<Self> {
        let slot = FontAssetSlot::parse(slot).ok_or_else(|| {
            RenderError::InvalidInput(format!(
                "unknown font asset slot '{slot}'; use body-regular, body-bold, body-italic, body-bold-italic, or mono-regular"
            ))
        })?;
        self.with_font_asset_bytes(slot, bytes)
    }

    /// Pin CSS `font-weight` for a host-supplied (or VF-shared) slot.
    ///
    /// Variable `wght` faces instance at this location; static faces ignore the
    /// pin. Valid range is 1..=1000.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] when `weight` is outside 1..=1000.
    pub fn with_font_slot_weight(mut self, slot: FontAssetSlot, weight: u16) -> Result<Self> {
        self.font_assets.set_slot_weight(slot, weight)?;
        Ok(self)
    }

    /// Pin CSS `font-weight` using the stable slot spelling.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] for unknown slots or out-of-range
    /// weights.
    pub fn with_font_slot_weight_name(self, slot: &str, weight: u16) -> Result<Self> {
        let slot = FontAssetSlot::parse(slot).ok_or_else(|| {
            RenderError::InvalidInput(format!(
                "unknown font asset slot '{slot}'; use body-regular, body-bold, body-italic, body-bold-italic, or mono-regular"
            ))
        })?;
        self.with_font_slot_weight(slot, weight)
    }

    /// Return a copy with the given document title.
    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Return a copy with the given publication author metadata.
    #[must_use]
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// Return a copy with an explicit UTC Unix timestamp for PDF CreationDate/ModDate.
    #[must_use]
    pub fn with_metadata_epoch_seconds(mut self, seconds: u64) -> Self {
        self.metadata_epoch_seconds = Some(seconds);
        self
    }

    /// Return a copy with raw HTML passthrough enabled or disabled.
    #[must_use]
    pub fn with_allow_raw_html(mut self, allow: bool) -> Self {
        self.allow_raw_html = allow;
        self
    }

    /// Return a copy with code-block line numbers enabled or disabled for PDF.
    #[must_use]
    pub fn with_code_line_numbers(mut self, line_numbers: bool) -> Self {
        self.code_line_numbers = line_numbers;
        self
    }

    /// Return a copy with one caller-provided PDF image asset attached.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] when the Markdown destination is
    /// blank. Image byte validation happens during PDF rendering so callers get
    /// the same supported-format behavior on native and WASM targets.
    pub fn with_pdf_image_asset(
        mut self,
        destination: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<Self> {
        let destination = destination.into();
        if destination.trim().is_empty() {
            return Err(RenderError::InvalidInput(
                "image asset destination must not be blank".to_string(),
            ));
        }
        self.pdf_image_assets
            .push(PdfImageAsset::new(destination, bytes));
        Ok(self)
    }

    /// Return a copy with running page numbers enabled or disabled for PDF output.
    #[must_use]
    pub fn with_page_numbers(mut self, page_numbers: bool) -> Self {
        self.page_numbers = page_numbers;
        self
    }

    /// Return a copy with running PDF header/footer chrome.
    #[must_use]
    pub fn with_running(mut self, running: crate::PdfRunningContent) -> Self {
        self.running = running;
        self
    }

    /// Return a copy with a base body font size override in points.
    #[must_use]
    pub fn with_base_font_size(mut self, points: f32) -> Self {
        self.base_font_size = Some(points);
        self
    }

    /// Return a copy with a uniform typographic font scale multiplier.
    #[must_use]
    pub fn with_font_scale(mut self, scale: f32) -> Self {
        self.font_scale = Some(scale);
        self
    }

    /// Return a copy with a per-step heading scale ratio override.
    #[must_use]
    pub fn with_heading_scale(mut self, ratio: f32) -> Self {
        self.heading_scale = Some(ratio);
        self
    }

    /// Return a copy with an H1 size override, as a multiple of the body size.
    #[must_use]
    pub fn with_h1_scale(mut self, ratio: f32) -> Self {
        self.h1_scale = Some(ratio);
        self
    }

    /// Return a copy with a nominal table font size override in points.
    #[must_use]
    pub fn with_table_font_size(mut self, points: f32) -> Self {
        self.table_font_size = Some(points);
        self
    }

    /// Return a copy with an adaptive target page budget for PDF generation.
    #[must_use]
    pub fn with_fit_to_pages(mut self, pages: usize) -> Self {
        self.fit_to_pages = Some(pages);
        self
    }

    /// Return a copy with source-aware smart punctuation enabled or disabled.
    #[must_use]
    pub fn with_smart_punctuation(mut self, enabled: bool) -> Self {
        self.smart_punctuation = enabled;
        self
    }

    /// Parse once while retaining diagnostics in the original source coordinates.
    /// Punctuation must run here, before escapes and references lose provenance.
    pub(crate) fn parse_source(
        &self,
        markdown: &str,
    ) -> (crate::Document, Vec<crate::ParseDiagnostic>) {
        if self.smart_punctuation {
            crate::parse::parse_smart_with_diagnostics(markdown, self.profile)
        } else {
            let mut parsed = parse_markdown_spanned_with_profile(markdown, self.profile);
            let diagnostics = std::mem::take(&mut parsed.diagnostics);
            (parsed.into_document(), diagnostics)
        }
    }

    pub(crate) fn html_options(&self) -> HtmlOptions {
        let mut theme = self.theme.clone();
        if let Some(scale) = self.font_scale {
            theme = theme.with_font_scale(crate::FontScale::from_factor(scale));
        }
        HtmlOptions {
            theme,
            title: self.title.clone(),
            author: self.author.clone(),
            custom_css: self.custom_css.clone(),
            allow_raw_html: self.allow_raw_html,
            font_assets: self.font_assets.clone(),
            image_assets: self.pdf_image_assets.clone(),
            lang: self.lang.clone(),
            profile: self.profile,
            toc: self.toc,
            toc_depth: self.toc_depth,
            html_font_format: self.html_font_format,
            font_embedding: self.font_embedding,
        }
    }

    pub(crate) fn pdf_options(&self) -> PdfOptions {
        let mut theme = self.theme.clone();
        if let Some(value) = self.pdf_line_height {
            theme.spacing.line_height = value;
        }
        if let Some(value) = self.pdf_table_cell_padding_x_em {
            theme.spacing.table_cell_padding_x_em = value;
        }
        if let Some(value) = self.pdf_table_cell_padding_y_em {
            theme.spacing.table_cell_padding_y_em = value;
        }
        let mut base_font_size = self.base_font_size;
        if let Some(scale) = self.font_scale {
            let fs = crate::FontScale::from_factor(scale);
            theme = theme.with_font_scale(fs);
            if base_font_size.is_none() {
                base_font_size = Some(fs.pdf_base_pt());
            }
        }
        PdfOptions {
            theme,
            use_theme_spacing: self.use_theme_spacing,
            title: self.title.clone(),
            author: self.author.clone(),
            metadata_epoch_seconds: self.metadata_epoch_seconds,
            allow_raw_html: self.allow_raw_html,
            code_line_numbers: self.code_line_numbers,
            page_numbers: self.page_numbers,
            footnote_backlinks: self.footnote_backlinks,
            split_footnotes: self.split_footnotes,
            running: self.running.clone(),
            base_font_size,
            heading_scale: self.heading_scale,
            h1_scale: self.h1_scale,
            table_font_size: self.table_font_size,
            image_assets: self.pdf_image_assets.clone(),
            font_assets: self.font_assets.clone(),
            lang: self.lang.clone(),
            profile: self.profile,
            toc: self.toc,
            toc_depth: self.toc_depth,
            fit_to_pages: self.fit_to_pages,
            microtype: self.microtype,
            gradual_demerits: self.gradual_demerits,
            river_penalty: self.river_penalty,
            ragged_right: self.ragged_right,
            optimal_pagination: self.optimal_pagination || self.strict_pagination,
            strict_pagination: self.strict_pagination,
            pareto_line_breaking: self.pareto_line_breaking,
        }
    }

    /// Apply comma-separated typography tokens from a browser host:
    /// `homogeneous`, `antiriver`, `pareto`, `optimal-pagination`,
    /// `strict-pagination` (which also enables optimal pagination),
    /// `footnote-backlinks` (return navigation from PDF notes), `split-footnotes`
    /// (text-note continuation, including optimal/strict pagination), `theme-spacing`
    /// (literal shared leading and table padding in PDF), and the
    /// `ragged-right` (flush-left body text), and the microtype modes `off`,
    /// `protrusion`, `full`, `all`, `protrusion-only` and `expansion`, as in
    /// the CLI. Empty or absent is a no-op. `microtype-expansion=0..50` sets
    /// the expansion budget in per mille, whatever the token order, and
    /// `h1-scale=1..4` sets the H1 size in body sizes. `line-height=1..4`,
    /// `table-padding-x=0..8` and `table-padding-y=0..8` override PDF spacing
    /// and imply `theme-spacing`. Numbers are admitted at host precision
    /// before conversion to the renderer's `f32` tokens.
    ///
    /// # Errors
    /// Names the first unknown token.
    pub fn apply_typography_tokens(
        &mut self,
        tokens: Option<&str>,
    ) -> std::result::Result<(), String> {
        let mut expansion = None;
        for token in tokens.unwrap_or_default().split(',').map(str::trim) {
            if let Some((name, value)) = token.split_once('=') {
                if name == "microtype-expansion" {
                    let budget = value
                        .parse::<u16>()
                        .ok()
                        .filter(|budget| {
                            *budget <= crate::layout::MicrotypeOptions::MAX_EXPANSION_PER_MILLE
                        })
                        .ok_or_else(|| {
                            format!(
                                "microtype-expansion must be an integer in 0..={}",
                                crate::layout::MicrotypeOptions::MAX_EXPANSION_PER_MILLE
                            )
                        })?;
                    expansion = Some(budget);
                    continue;
                }
                if name == "h1-scale" {
                    let ratio = value
                        .parse::<f64>()
                        .ok()
                        .filter(|ratio| ratio.is_finite() && (1.0..=4.0).contains(ratio))
                        .ok_or_else(|| "h1-scale must be finite and in 1..=4".to_string())?;
                    self.h1_scale = Some(ratio as f32);
                    continue;
                }
                let (destination, min, max) = match name {
                    "line-height" => (&mut self.pdf_line_height, 1.0, 4.0),
                    "table-padding-x" => (&mut self.pdf_table_cell_padding_x_em, 0.0, 8.0),
                    "table-padding-y" => (&mut self.pdf_table_cell_padding_y_em, 0.0, 8.0),
                    _ => return Err(format!("unknown typography option '{token}'")),
                };
                let number = value
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && (min..=max).contains(value))
                    .ok_or_else(|| format!("{name} must be finite and in {min}..={max}"))?;
                *destination = Some(number as f32);
                self.use_theme_spacing = true;
                continue;
            }
            match token {
                "" => {}
                "homogeneous" => self.gradual_demerits = true,
                "antiriver" => self.river_penalty = true,
                "ragged-right" => self.ragged_right = true,
                "pareto" => self.pareto_line_breaking = true,
                "optimal-pagination" => self.optimal_pagination = true,
                "footnote-backlinks" => self.footnote_backlinks = true,
                "split-footnotes" => self.split_footnotes = true,
                "theme-spacing" => self.use_theme_spacing = true,
                "strict-pagination" => {
                    self.strict_pagination = true;
                    self.optimal_pagination = true;
                }
                other => {
                    if let Some(microtype) = crate::layout::MicrotypeOptions::from_mode_name(other)
                    {
                        self.microtype = microtype;
                        continue;
                    }
                    return Err(format!(
                        "unknown typography option '{other}'; expected homogeneous, antiriver, \
                         pareto, ragged-right, optimal-pagination, strict-pagination, footnote-backlinks, split-footnotes, theme-spacing, \
                         a microtype mode (protrusion, full, all, protrusion-only, expansion, off), \
                         microtype-expansion=N or h1-scale=R"
                    ));
                }
            }
        }
        if let Some(budget) = expansion {
            self.microtype = self.microtype.with_expansion_per_mille(budget);
        }
        Ok(())
    }
}

/// Recoverable parser or rendering diagnostic for browser/editor hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmDiagnostic {
    /// Stable classification when available; independent of message text.
    pub code: Option<&'static str>,
    /// Stable severity spelling: `warning` or `error`.
    pub severity: &'static str,
    /// Diagnostic byte start offset in the original Markdown. Render findings
    /// with no source coordinate use an empty `0..0` range.
    pub start: usize,
    /// Diagnostic byte end offset in the original Markdown.
    pub end: usize,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Render result bytes plus metadata that a JS/TS wrapper can map into a Blob
/// and diagnostics panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmRenderOutput {
    /// Output format.
    pub format: WasmOutputFormat,
    /// Browser MIME type for `bytes`.
    pub mime_type: &'static str,
    /// Default file extension for download UI.
    pub extension: &'static str,
    /// Rendered bytes. HTML is UTF-8; PDF is binary.
    pub bytes: Vec<u8>,
    /// Recoverable parser and rendering diagnostics.
    pub diagnostics: Vec<WasmDiagnostic>,
    /// Source size in bytes.
    pub source_len: usize,
}

impl WasmRenderOutput {
    /// Rendered byte length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// True when no rendered bytes were produced.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Borrow HTML output as UTF-8 text when this result is HTML.
    #[must_use]
    pub fn html(&self) -> Option<&str> {
        if self.format == WasmOutputFormat::Html {
            std::str::from_utf8(&self.bytes).ok()
        } else {
            None
        }
    }

    /// Dependency-free diagnostics JSON for editor/browser panels.
    #[must_use]
    pub fn diagnostics_json(&self) -> String {
        diagnostics_json(&self.diagnostics)
    }
}

/// Render Markdown to self-contained HTML bytes using browser/WASM-safe options.
///
/// # Errors
/// Propagates renderer errors. Use
/// [`WasmRenderOptions::with_custom_css_bytes`] to validate byte-supplied CSS
/// before rendering.
pub fn render_html(markdown: &str, options: &WasmRenderOptions) -> Result<WasmRenderOutput> {
    let (doc, parse_diagnostics) = options.parse_source(markdown);
    let diagnostics = wasm_diagnostics(&parse_diagnostics);
    let html = render_html_document(&doc, &options.html_options())?;
    Ok(WasmRenderOutput {
        format: WasmOutputFormat::Html,
        mime_type: WasmOutputFormat::Html.mime_type(),
        extension: WasmOutputFormat::Html.extension(),
        bytes: html.into_bytes(),
        diagnostics,
        source_len: markdown.len(),
    })
}

/// Render Markdown to deterministic PDF bytes using browser/WASM-safe options.
///
/// # Errors
/// Propagates renderer errors.
pub fn render_pdf(markdown: &str, options: &WasmRenderOptions) -> Result<WasmRenderOutput> {
    let (doc, parse_diagnostics) = options.parse_source(markdown);
    let mut diagnostics = wasm_diagnostics(&parse_diagnostics);
    let pdf_options = options.pdf_options();
    // Use findings from the completed render, with its actual profile, fitted
    // options and measured lines, rather than repeating a warning preflight.
    let rendered = render_pdf_document_with_diagnostics(
        &doc,
        &pdf_options,
        PdfASettings::OFF,
        PdfEmitOptions::default(),
    )?;
    for warning in rendered.warnings {
        diagnostics.push(WasmDiagnostic {
            code: None,
            severity: "warning",
            start: 0,
            end: 0,
            message: warning.message(),
        });
    }
    Ok(WasmRenderOutput {
        format: WasmOutputFormat::Pdf,
        mime_type: WasmOutputFormat::Pdf.mime_type(),
        extension: WasmOutputFormat::Pdf.extension(),
        bytes: rendered.bytes,
        diagnostics,
        source_len: markdown.len(),
    })
}

/// Convert one completed book emission into the shared browser result shape.
/// Book parser findings retain their chapter coordinates in sourceDiagnostics;
/// a render warning has no invented offset in the concatenated input files.
#[cfg(feature = "wasm-bindgen")]
pub(crate) fn book_pdf_output(
    report: crate::book::BookPdfRenderReport,
    source_len: usize,
) -> WasmRenderOutput {
    const MAX_FINDINGS: usize = 4096;
    const MAX_MESSAGE_BYTES: usize = 2048;
    const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
    // Leave room for one explicit incomplete-report finding, including escaped
    // JSON and the largest possible decimal counters on supported targets.
    const SUMMARY_RESERVE_BYTES: usize = 512;
    let total = report.warnings.len();
    let mut diagnostics = Vec::new();
    let mut json_bytes = 2usize;
    let mut shortened = 0usize;
    for warning in report.warnings {
        if diagnostics.len() >= MAX_FINDINGS - 1 {
            break;
        }
        let mut message = warning.message();
        let truncated = message.len() > MAX_MESSAGE_BYTES;
        if truncated {
            const SUFFIX: &str = "… (message shortened)";
            let mut end = MAX_MESSAGE_BYTES - SUFFIX.len();
            while !message.is_char_boundary(end) {
                end -= 1;
            }
            message.truncate(end);
            message.push_str(SUFFIX);
        }
        let diagnostic = WasmDiagnostic {
            code: Some(warning.code()),
            severity: "warning",
            start: 0,
            end: 0,
            message,
        };
        let entry_bytes = diagnostics_json(std::slice::from_ref(&diagnostic)).len() - 2
            + usize::from(!diagnostics.is_empty());
        if json_bytes + entry_bytes > MAX_JSON_BYTES - SUMMARY_RESERVE_BYTES {
            break;
        }
        json_bytes += entry_bytes;
        shortened += usize::from(truncated);
        diagnostics.push(diagnostic);
    }
    let omitted = total - diagnostics.len();
    if omitted != 0 || shortened != 0 {
        diagnostics.push(WasmDiagnostic {
            code: Some("book_render_diagnostics_truncated"),
            severity: "warning",
            start: 0,
            end: 0,
            message: format!(
                "Book PDF diagnostic display is incomplete: {omitted} additional finding(s) \
                 omitted and {shortened} displayed message(s) shortened to stay within \
                 the browser report limits. The native BookPdfRenderReport retains \
                 the complete typed findings."
            ),
        });
    }
    WasmRenderOutput {
        format: WasmOutputFormat::Pdf,
        mime_type: WasmOutputFormat::Pdf.mime_type(),
        extension: WasmOutputFormat::Pdf.extension(),
        bytes: report.bytes,
        diagnostics,
        source_len,
    }
}

/// Admit the additive browser image-band ABI before changing settings or
/// copying image payloads. Empty destinations denote absent header/footer logos;
/// nonempty keys reference existing, explicitly supplied image assets.
#[cfg(feature = "wasm-bindgen")]
pub(crate) fn running_images_from_abi(
    destinations: Vec<String>,
    positions: Vec<u32>,
    heights: Vec<u32>,
) -> std::result::Result<[Option<crate::PdfRunningImage>; 2], &'static str> {
    if destinations.is_empty() && positions.is_empty() && heights.is_empty() {
        return Ok([None, None]);
    }
    if destinations.len() != 2 || positions.len() != 2 || heights.len() != 2 {
        return Err(
            "running images require two destinations, positions and heights: header, footer",
        );
    }
    let mut result = [None, None];
    for (index, ((dest, position), height)) in destinations
        .into_iter()
        .zip(positions)
        .zip(heights)
        .enumerate()
    {
        if dest.is_empty() {
            if position != 0 || height != 0 {
                return Err("an absent running image cannot have a position or height");
            }
            continue;
        }
        if dest.len() > 4096 || dest.trim().is_empty() || dest.trim() != dest {
            return Err(
                "running image destinations require 1..4096 UTF-8 bytes without outer whitespace",
            );
        }
        let position = match position {
            0 => crate::PdfRunningImagePosition::Left,
            1 => crate::PdfRunningImagePosition::Right,
            _ => return Err("running image position must be 0 (left) or 1 (right)"),
        };
        let height_pt = match height {
            0 => None,
            value => Some(
                u16::try_from(value).map_err(|_| "running image height exceeds 65535 points")?,
            ),
        };
        result[index] = Some(crate::PdfRunningImage {
            dest,
            position,
            height_pt,
        });
    }
    Ok(result)
}

/// Stable JSON capability surface for browser/WASM packaging and tests.
#[must_use]
pub fn capabilities_json() -> String {
    "{\"schema\":\"fmd-wasm-capabilities-v1\",\
     \"outputs\":[\"html\",\"pdf\",\"svg\",\"epub\",\"interactive-html\",\"diff-html\",\"book-site\",\"book-pdf\"],\
     \"input\":\"markdown_utf8\",\
     \"font_collections\":{\"formats\":[\"ttc\",\"otc\"],\"versions\":[1,2],\"max_bytes\":33554432,\"max_faces\":1024,\"output\":\"standalone_sfnt\"},\
     \"html\":{\"mime_type\":\"text/html; charset=utf-8\",\"self_contained\":true,\"custom_css_utf8\":true,\"image_assets\":\"png_svg_v0_host_supplied_bytes\",\"font_assets\":\"ttf_v0_host_supplied_bytes\",\"font_outline_formats\":[\"truetype_glyf\",\"opentype_cff1\"],\"font_slot_weight\":\"css_1_to_1000_variable_wght\"},\
     \"pdf\":{\"mime_type\":\"application/pdf\",\"deterministic_metadata_epoch\":true,\"image_assets\":\"png_svg_v0_host_supplied_bytes\",\"font_assets\":\"ttf_v0_host_supplied_bytes\",\"font_outline_formats\":[\"truetype_glyf\",\"opentype_cff1\"],\"font_slot_weight\":\"css_1_to_1000_variable_wght\",\"running_content\":{\"binding\":\"renderPdfConfiguredRunning\",\"slots\":[\"header.left\",\"header.center\",\"header.right\",\"footer.left\",\"footer.center\",\"footer.right\"],\"tokens\":[\"page\",\"pages\",\"title\",\"author\",\"date\"],\"rules\":true,\"skip_first_page\":true,\"images\":true,\"image_binding\":\"renderPdfConfiguredRunningImages\",\"image_positions\":[\"left\",\"right\"],\"image_height\":\"optional_positive_integer_points\"}},\
     \"diagnostics\":{\"source_spans\":\"byte_offsets\",\"json\":true},\
     \"document_intelligence\":{\"stats\":true,\"readability\":true,\"structural_lint\":true,\"accessibility_audit\":true,\"search_index\":true},\
     \"workflows\":{\"semantic_ast_diff\":true,\"in_memory_book_builder\":true,\"recursive_transclusion\":true,\"mermaid_to_svg\":true},\
     \"runtime_assumptions\":{\"filesystem\":false,\"process\":false,\"network\":false,\"threads\":false},\
     \"theme\":"
        .to_string()
        + &Theme::default().to_config_json()
        + "}"
}

fn wasm_diagnostics(diagnostics: &[crate::ParseDiagnostic]) -> Vec<WasmDiagnostic> {
    diagnostics
        .iter()
        .map(|diagnostic| WasmDiagnostic {
            code: Some(diagnostic.code),
            severity: severity_str(diagnostic.severity),
            start: diagnostic.span.start,
            end: diagnostic.span.end,
            message: diagnostic.message.clone(),
        })
        .collect()
}

const fn severity_str(severity: DiagnosticSeverity) -> &'static str {
    match severity {
        DiagnosticSeverity::Warning => "warning",
        DiagnosticSeverity::Error => "error",
    }
}

fn diagnostics_json(diagnostics: &[WasmDiagnostic]) -> String {
    let mut out = String::from("[");
    for (idx, diagnostic) in diagnostics.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"severity\":\"");
        json_escape_into(diagnostic.severity, &mut out);
        out.push_str("\",\"start\":");
        out.push_str(&diagnostic.start.to_string());
        out.push_str(",\"end\":");
        out.push_str(&diagnostic.end.to_string());
        out.push_str(",\"message\":\"");
        json_escape_into(&diagnostic.message, &mut out);
        out.push('"');
        if let Some(code) = diagnostic.code {
            out.push_str(",\"code\":\"");
            json_escape_into(code, &mut out);
            out.push('"');
        }
        out.push('}');
    }
    out.push(']');
    out
}

fn json_escape_into(s: &str, out: &mut String) {
    let bytes = s.as_bytes();
    let mut clean_start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0..=0x1f | 0x7f => " ",
            _ => continue,
        };
        if clean_start < i {
            out.push_str(&s[clean_start..i]);
        }
        out.push_str(esc);
        clean_start = i + 1;
    }
    if clean_start < s.len() {
        out.push_str(&s[clean_start..]);
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod render_warning_tests {
    use super::{WasmRenderOptions, render_pdf};

    #[test]
    fn pdf_render_surfaces_dropped_image_and_missing_glyph_warnings() {
        // An image with no host-supplied asset (dropped to alt text) and a
        // hieroglyph unsupported by every bundled face must both surface as
        // "warning" diagnostics. Keep this independent of the optional CJK
        // fallback so every browser profile reports degraded output
        // (parity with the native CLI's stderr warnings).
        let out = render_pdf(
            "![chart](missing.png)\n\n\u{13000} body",
            &WasmRenderOptions::default(),
        )
        .unwrap();
        assert!(!out.is_empty());
        let warnings: Vec<&str> = out
            .diagnostics
            .iter()
            .filter(|d| d.severity == "warning")
            .map(|d| d.message.as_str())
            .collect();
        assert!(
            warnings.iter().any(|m| m.contains("missing.png")),
            "expected an unresolved-image warning, got {warnings:?}"
        );
        assert!(
            warnings.iter().any(|m| m.contains("glyph")),
            "expected a missing-glyph warning, got {warnings:?}"
        );
    }

    #[test]
    fn clean_pdf_render_reports_no_render_warnings() {
        // Plain ASCII with no images must not fabricate warnings.
        let out = render_pdf("# Title\n\nPlain body.", &WasmRenderOptions::default()).unwrap();
        assert!(
            out.diagnostics.iter().all(|d| d.severity != "warning"),
            "unexpected warnings: {:?}",
            out.diagnostics
        );
    }
}

#[cfg(all(test, feature = "wasm-bindgen"))]
mod book_report_tests {
    use super::book_pdf_output;
    use crate::book::BookPdfRenderReport;
    use crate::{
        PdfPageBreakReport, PdfPaginationReport, PdfPaginationStrategy, PdfParagraphVariantReport,
        RenderWarning,
    };

    fn report(warnings: Vec<RenderWarning>) -> BookPdfRenderReport {
        BookPdfRenderReport {
            bytes: b"owned PDF bytes".to_vec(),
            pagination: PdfPaginationReport {
                page_breaks: PdfPageBreakReport {
                    requested_optimal: false,
                    strategy: PdfPaginationStrategy::Greedy,
                    fallback: None,
                },
                paragraph_variants: PdfParagraphVariantReport::default(),
            },
            warnings,
        }
    }

    #[test]
    fn book_report_bounds_findings_and_preserves_stable_codes_without_source_offsets() {
        let output = book_pdf_output(
            report(vec![
                RenderWarning::UnresolvedImage("missing.png".into());
                5000
            ]),
            123,
        );
        assert_eq!(output.bytes, b"owned PDF bytes");
        assert_eq!(output.source_len, 123);
        assert_eq!(output.diagnostics.len(), 4096);
        assert_eq!(output.diagnostics[0].code, Some("unresolved_image"));
        assert_eq!(
            output.diagnostics[4095].code,
            Some("book_render_diagnostics_truncated")
        );
        assert!(
            output.diagnostics[4095]
                .message
                .contains("905 additional finding(s) omitted")
        );
        assert!(
            output
                .diagnostics
                .iter()
                .all(|finding| finding.start == 0 && finding.end == 0)
        );
        assert!(output.diagnostics_json().len() <= 4 * 1024 * 1024);
    }

    #[test]
    fn book_report_bounds_utf8_messages_and_exact_escaped_json_with_an_explicit_summary() {
        // Escapes cost more JSON bytes than UTF-8 bytes. The bound must admit
        // actual wire size rather than estimate from message lengths alone.
        let destination = "中\"\\\n\t".repeat(1000);
        let output = book_pdf_output(
            report(vec![RenderWarning::UnresolvedImage(destination); 3000]),
            999,
        );
        assert!(output.diagnostics.len() < 3000);
        assert!(
            output
                .diagnostics
                .iter()
                .all(|finding| finding.message.len() <= 2048)
        );
        assert!(output.diagnostics_json().len() <= 4 * 1024 * 1024);
        assert_eq!(
            output.diagnostics.last().and_then(|finding| finding.code),
            Some("book_render_diagnostics_truncated")
        );
        assert!(
            output.diagnostics[0]
                .message
                .ends_with("… (message shortened)")
        );
    }

    #[test]
    fn clean_book_report_is_explicitly_audited_without_inventing_warnings() {
        let output = book_pdf_output(report(Vec::new()), 0);
        assert_eq!(output.diagnostics_json(), "[]");
        assert_eq!(output.format.as_str(), "pdf");
    }
}
