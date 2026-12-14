//! # franken_markdown
//!
//! A pure-Rust, dependency-lean, ultra-fast Markdown renderer. It takes a `.md`
//! file or raw Markdown text and renders it to either:
//!
//! * a **self-contained ("all-in-one") HTML** document that looks incredible by
//!   default (Cursor/GitHub-preview-like) and accepts a custom stylesheet, or
//! * a **tiny, deterministic PDF**. The current v0 writer embeds curated
//!   per-document font subsets with real metrics, focused GPOS kerning, GSUB
//!   ligatures, Knuth-Plass paragraph breaking, deterministic discretionary
//!   hyphenation/justification for body paragraphs, tagged-PDF structure, and
//!   selectable text; the roadmap adds deeper page layout (full widow/orphan
//!   control, keep-with-next, and richer block pagination).
//!
//! The library has **zero third-party dependencies** — every component (the
//! Markdown parser, the HTML emitter, the font/text subsystem, the line-breaking
//! and layout engine, and the PDF writer) is our own focused code. See
//! `COMPREHENSIVE_PLAN_FOR_FRANKEN_MARKDOWN.md`.
//!
//! ## Status
//!
//! Early but capable. The HTML path renders today with clean-room syntax
//! highlighting for common documentation languages. The PDF path renders a
//! compact deterministic embedded-font v0 with high-typography paragraph
//! layout; deeper page-builder polish is still being built out and tracked in
//! beads. Nothing here is final.
#![forbid(unsafe_code)]
#![cfg_attr(coverage_nightly, feature(coverage_attribute))]
#![cfg_attr(not(feature = "cli"), allow(dead_code))]

// Lets in-crate modules written against `franken_markdown::...` public paths
// compile both standalone (test harnesses) and in-tree.
extern crate self as franken_markdown;

pub mod anchors;
pub mod ast;
pub mod block_flow;
pub mod book;
pub mod caret;
pub mod code_table_flow;
pub mod compress;
pub mod dep_invalidation;
pub mod diagrams;
pub mod diff;
pub mod display;
pub mod doc_stats;
mod emoji_shortcodes;
pub mod error;
pub mod flow;
pub mod flow_display;
pub mod font_context;
pub mod fonts;
mod footnotes;
pub mod highlight;
pub mod html;
pub mod lang_capabilities;
pub mod lang_cplusplus;
pub mod lang_csharp;
pub mod lang_dispatch;
pub mod lang_go;
pub mod lang_html;
pub mod lang_java;
pub mod lang_javascript;
pub mod lang_jsx;
pub mod lang_python;
pub mod lang_shell;
pub mod lang_sql;
pub mod lang_swift;
pub mod lang_tsx;
pub mod lang_typescript;
pub mod layout;
pub mod lex_c;
pub mod lex_css;
pub mod lex_toml;
pub mod lex_yaml;
pub mod math_display;
pub mod md_gen;
pub mod paged_height;
pub mod pagination;
pub mod parse;
pub mod pdf;
pub mod pdfa;
pub mod resume;
pub mod safe_html;
pub mod smart_punctuation;
pub use smart_punctuation::smarten_punctuation;
pub mod scanner;
pub mod source_map;
// The origin rewriter is pure; native shells and explicit-source books share it.
#[path = "cli/source_origins.rs"]
pub(crate) mod source_origins;
pub mod span;
/// The font subsystem, factored into the `fmd-font` workspace crate
/// (sfnt reader + glyf outline decoder). Re-exported under its historical
/// module name so `crate::text::Font` and the public
/// `franken_markdown::text::*` surface are unchanged.
pub use fmd_font as text;
/// The TeX-mathematics layout and MathML engine, factored into the
/// `fmd-math` workspace crate.
pub use fmd_math as math;
pub mod brotli;
pub mod epub;
pub mod interactive;
pub mod search_index;
pub mod svg;
mod table_columns;
mod table_format;
pub mod theme;
mod toc;
pub mod transclude;
pub mod wasm;
pub mod woff1;
pub mod woff2;
pub mod zip;

#[cfg(feature = "wasm-bindgen")]
pub mod wasm_abi;

#[cfg(feature = "cli")]
pub mod cli;
#[cfg(feature = "cli")]
pub mod config;
#[cfg(feature = "cli")]
pub(crate) mod file_write;
pub mod verify;
#[cfg(feature = "cli")]
pub mod watch;
// Native-only batch renderer; pulls Asupersync. Never compiled for the core,
// `--no-default-features`, or wasm builds.
#[cfg(feature = "batch")]
pub mod batch;
// Native-only MCP stdio server. Never compiled for the core or wasm builds.
#[cfg(feature = "mcp")]
pub mod mcp;

pub use ast::{
    Align, Block, DefinitionItem, Document, Inline, List, ListItem, Table, TableCellSpan,
    TableColumnSpan, TableRowSpan, TableSpanCursor, TableSpans,
};
pub use block_flow::{
    BlockFlowEngine, BlockFlowError, BlockHeightIndex, FIXED_POINT_SCALE, FlowBlockItem,
    LineBreakCache, ListMarker, LogicalHeight, MAX_NESTING_DEPTH, MAX_PARAGRAPH_LINES,
    ScrollAnchor,
};
pub use book::{
    Book, BookChapter, BookHeading, BookInput, book_pdf_document, build_book,
    build_book_with_diagnostics_and_profile, build_book_with_profile, chapter_headings,
    inject_book_nav, out_name, rewrite_links_for_site,
};
pub use caret::{CaretStyle, ColorMode, render_caret, render_parse_diagnostic};
pub use code_table_flow::{
    CodeFenceFlow, CodeTableError, ConstrainedTableFlow, MAX_COLUMN_WIDTH, MAX_COLUMNS_BUDGET,
    MAX_MEASURE_ROWS, MIN_COLUMN_WIDTH, TableCell, TableConstraints,
};
pub use compress::zlib_decompress;
pub use diagrams::{is_diagram_code, render_diagram_svg};
pub use diff::{DiffBlock, DiffInline, DiffStats, DocumentDiff, compute_diff};
pub use display::{
    AccessibleReadingNode, AccessibleReadingRole, DisplayClip, DisplayImage, DisplayItem,
    DisplayList, DisplayRect, DisplaySemanticAnchor, DisplayTextRun, DisplayVectorPath,
    VectorShapeType,
};
pub use doc_stats::{
    DocFinding, DocumentStats, DocumentStructure, OutlineHeading, compute_doc_stats,
};
pub use epub::render_epub;
pub use error::{RenderError, Result};
pub use flow::{
    FlowBudgets, FlowConstraints, FlowError, FlowLine, FlowOutput, HeadlessFlowConsumer,
};
pub use flow_display::{
    AssetRequest, AssetRequestId, AssetResult, DisplayBlock, FlowDisplayError,
    ResumableFlowDisplay, StepResult, UnresolvedAsset,
};
pub use footnotes::{EndnoteTarget, PreparedEndnotes};
pub use interactive::{render_interactive_html, render_interactive_html_checked};
pub use lang_dispatch::{
    DispatchAuditReceipt, DispatchError, DispatchRequest, DispatchResult, LanguageId,
    LanguageRegistry, LanguageRouteRegistration, MAX_ALIASES_PER_ROUTE, MAX_REGISTERED_LANGUAGES,
    QualificationStatus, ResourceCounters, digest_spans, fnv1a_64,
};
pub use math_display::{
    DiagramDisplay, DiagramError, MathDisplay, MathDisplayError, contains_hostile_markup,
    diagram_anchor, diagram_fallback, diagram_to_display, diagram_to_display_with_fallback,
    extract_diagram_blocks, extract_math_spans, is_diagram_language, layout_to_display,
    math_anchor, math_to_display,
};
pub use md_gen::{ADVERSARIES, Adversary, GenOptions, Lcg, adversarial, generate};
pub use paged_height::{
    DEFAULT_PAGE_CAPACITY, HeightRefinementTransaction, Page, PagedHeightDirectory,
    PagedHeightIndex,
};
pub use parse::{ParseProfile, ParseStageSummary, SpannedParseProfile};
pub use pdf::{
    PdfCompression, PdfEmitOptions, PdfPageBreakReport, PdfPageEmission, PdfPaginationFailure,
    PdfPaginationReport, PdfPaginationStrategy, PdfParagraphVariantReport,
    PdfParagraphVariantStatus, PdfProfile, PdfRenderOutput, PdfRenderReport, PdfStageSummary,
    RenderWarning, render_warnings,
};
pub use pdfa::{PdfAMode, PdfASettings};
pub use resume::{
    CHECKPOINT_MAGIC, CHECKPOINT_VERSION, CheckpointError, CoalescedSpan, CommentState, FeedReport,
    LexerCheckpoint, MAX_CHECKPOINT_BYTES, MAX_COMMENT_DEPTH, MAX_INTERPOLATION_DEPTH,
    MAX_LANG_LEN, MAX_SUFFIX_BYTES, ResumableLexer, ResumeError, StringState, coalesce_spans,
    highlight_chunked, verify_whole_block_coalesced_equivalence,
};
pub use scanner::{
    ByteCandidateScan, ParserLineScan, TableFenceCandidateScan, WhitespaceScan,
    classify_ascii_whitespace, find_any_special_byte, find_html_escape, find_html_text_escape,
    find_pdf_escape, find_xml_attr_escape, scan_byte_candidates, scan_markdown_line,
    scan_table_or_fence_candidate,
};
pub use search_index::{SearchIndex, build_search_index, search_index_json};
pub use source_map::{
    DocumentSourceMap, HeadingSourceAnchor, RenderedElement, SourceMapError, TextSelectionRange,
};
pub use span::{
    CaptureId, DiagnosticSeverity, DisjointSourceRanges, NestedProvenanceGraph,
    NestedProvenanceNode, ParseDiagnostic, ProvenanceAuditReport, ProvenanceError, ProvenanceKind,
    ProvenanceNode, ProvenanceOracle, ProvenanceRelation, QualifiedSpan, SourceOrigin, SourceSpan,
    Spanned, SpannedBlock, SpannedDocument, SpannedInline, SpannedListItem, SpannedTable,
};
pub use svg::{SvgOptions, SvgReport, render_svg, render_svg_with_report};
pub use theme::{
    BaselineGrid, CodeLigatures, CodeTheme, DarkModePolicy, FontFamily, FontScale, MonoFontFamily,
    PageMargins, PageSize, PageStyle, SystemAppearance, Theme, ThemeColorScope, ThemeColors,
    ThemeSpacing, TypeScale, TypeScalePreset,
};
pub use transclude::expand_includes;
pub use zip::{ZipWriter, crc32};

/// Font program policy for standalone HTML and EPUB output.
///
/// Compact subsets minimize document size. Complete fonts preserve the source
/// character map and OpenType layout tables for browser and reader shaping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontEmbedding {
    /// Embed only the glyphs used in the document (the compact default).
    #[default]
    Subset,
    /// Embed the complete font, preserving its shaping tables at a larger size.
    Full,
}

impl FontEmbedding {
    /// Stable CLI/config spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "subset" => Some(Self::Subset),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    /// Stable CLI/config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Subset => "subset",
            Self::Full => "full",
        }
    }
}

/// Font container format for embedded `@font-face` programs in HTML output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HtmlFontFormat {
    /// Raw sfnt subset bytes: TrueType uses `data:font/ttf`, while CFF1
    /// OpenType uses `data:font/otf`. No WOFF container is added.
    Ttf,
    /// WOFF1-wrapped subset (`data:font/woff`) compressed with the renderer's
    /// own deterministic DEFLATE. ~45–55% smaller on the bundled faces and
    /// supported by every modern browser. Default since 0.4.1 (bead ge1t).
    #[default]
    Woff1,
    /// WOFF2-wrapped subset (`data:font/woff2`) compressed with the renderer's
    /// own clean-room Brotli encoder. ~65% smaller on the bundled faces and
    /// ~20% smaller than WOFF1. Supported by every modern browser.
    Woff2,
}

impl HtmlFontFormat {
    /// Stable CLI/config spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ttf" | "truetype" => Some(Self::Ttf),
            "woff" | "woff1" => Some(Self::Woff1),
            "woff2" => Some(Self::Woff2),
            _ => None,
        }
    }

    /// Stable CLI/config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ttf => "ttf",
            Self::Woff1 => "woff1",
            Self::Woff2 => "woff2",
        }
    }
}

/// Crate version exposed for embedders that need renderer provenance.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Font slot for caller-supplied font bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontAssetSlot {
    /// Proportional body regular face.
    BodyRegular,
    /// Proportional body bold face.
    BodyBold,
    /// Proportional body italic face.
    BodyItalic,
    /// Proportional body bold-italic face.
    BodyBoldItalic,
    /// Monospace/code regular face.
    MonoRegular,
}

impl FontAssetSlot {
    /// All renderer slots, in stable order.
    pub const ALL: [Self; 5] = [
        Self::BodyRegular,
        Self::BodyBold,
        Self::BodyItalic,
        Self::BodyBoldItalic,
        Self::MonoRegular,
    ];

    /// Parse stable browser/config spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "body-regular" | "body_regular" | "regular" => Some(Self::BodyRegular),
            "body-bold" | "body_bold" | "bold" => Some(Self::BodyBold),
            "body-italic" | "body_italic" | "italic" => Some(Self::BodyItalic),
            "body-bold-italic" | "body_bold_italic" | "bold-italic" | "bold_italic" => {
                Some(Self::BodyBoldItalic)
            }
            "mono-regular" | "mono_regular" | "mono" | "code" => Some(Self::MonoRegular),
            _ => None,
        }
    }

    /// Stable browser/config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BodyRegular => "body-regular",
            Self::BodyBold => "body-bold",
            Self::BodyItalic => "body-italic",
            Self::BodyBoldItalic => "body-bold-italic",
            Self::MonoRegular => "mono-regular",
        }
    }

    /// CSS `font-weight` used when the slot has no explicit pin.
    ///
    /// Regular / italic / mono default to 400; bold / bold-italic default to 700.
    #[must_use]
    pub const fn default_weight(self) -> u16 {
        match self {
            Self::BodyBold | Self::BodyBoldItalic => 700,
            Self::BodyRegular | Self::BodyItalic | Self::MonoRegular => 400,
        }
    }
}

/// Optional caller-supplied OpenType font bytes for renderer font slots.
///
/// Missing slots use the bundled deterministic fonts. Supplied slots may have
/// TrueType `glyf` outlines or supported name-keyed/CID-keyed CFF1 cubic outlines. HTML,
/// PDF, SVG and EPUB use the same bytes without filesystem, fontconfig, or
/// global mutable state. CFF2 and noncanonical CFF font matrices remain unsupported;
/// TTC/OTC collections require prior extraction to a standalone OpenType face.
/// Malformed or unsupported glyph programs are rejected when needed for a
/// subset or vector outline.
///
/// Per-slot `*_weight` pins CSS `font-weight` for **variable** host faces
/// (`wght` axis). The HTML/PDF loaders instance the face at that location and
/// embed the resulting static glyf. Static faces ignore the pin (a
/// [`RenderWarning::FontWeightIgnoredStatic`] is recorded). When `body_bold` is
/// empty and `body_regular` is a `wght` variable face, bold resolves from that
/// same file at the bold slot's effective weight (default 700).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontAssets {
    pub body_regular: Option<Vec<u8>>,
    pub body_bold: Option<Vec<u8>>,
    pub body_italic: Option<Vec<u8>>,
    pub body_bold_italic: Option<Vec<u8>>,
    pub mono_regular: Option<Vec<u8>>,
    /// Pinned CSS font-weight for [`FontAssetSlot::BodyRegular`]. `None` → 400.
    pub body_regular_weight: Option<u16>,
    /// Pinned CSS font-weight for [`FontAssetSlot::BodyBold`]. `None` → 700.
    pub body_bold_weight: Option<u16>,
    /// Pinned CSS font-weight for [`FontAssetSlot::BodyItalic`]. `None` → 400.
    pub body_italic_weight: Option<u16>,
    /// Pinned CSS font-weight for [`FontAssetSlot::BodyBoldItalic`]. `None` → 700.
    pub body_bold_italic_weight: Option<u16>,
    /// Pinned CSS font-weight for [`FontAssetSlot::MonoRegular`]. `None` → 400.
    pub mono_regular_weight: Option<u16>,
}

impl FontAssets {
    /// True when every slot will use bundled fallback fonts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.body_regular.is_none()
            && self.body_bold.is_none()
            && self.body_italic.is_none()
            && self.body_bold_italic.is_none()
            && self.mono_regular.is_none()
    }

    /// Return a copy with one slot populated after deterministic validation.
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] when the bytes are empty,
    /// malformed, or not supported by the clean-room TrueType/CFF1 subsetter.
    pub fn with_slot(mut self, slot: FontAssetSlot, bytes: impl Into<Vec<u8>>) -> Result<Self> {
        self.set_slot(slot, bytes)?;
        Ok(self)
    }

    /// Populate one slot after deterministic validation.
    ///
    /// # Errors
    /// See [`Self::with_slot`].
    pub fn set_slot(&mut self, slot: FontAssetSlot, bytes: impl Into<Vec<u8>>) -> Result<()> {
        let bytes = bytes.into();
        validate_font_asset(slot, &bytes)?;
        *self.bytes_mut(slot) = Some(bytes);
        Ok(())
    }

    /// Return a copy with a CSS `font-weight` pin for `slot`.
    ///
    /// Variable (`wght`) host faces instance at this location. Static faces
    /// ignore the pin. Valid range is 1..=1000 (CSS `font-weight`).
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] when `weight` is outside 1..=1000.
    pub fn with_slot_weight(mut self, slot: FontAssetSlot, weight: u16) -> Result<Self> {
        self.set_slot_weight(slot, weight)?;
        Ok(self)
    }

    /// Pin CSS `font-weight` for `slot`.
    ///
    /// # Errors
    /// See [`Self::with_slot_weight`].
    pub fn set_slot_weight(&mut self, slot: FontAssetSlot, weight: u16) -> Result<()> {
        validate_font_weight(slot, weight)?;
        *self.weight_mut(slot) = Some(weight);
        Ok(())
    }

    /// Explicit pin for `slot`, if any.
    #[must_use]
    pub fn slot_weight(&self, slot: FontAssetSlot) -> Option<u16> {
        match slot {
            FontAssetSlot::BodyRegular => self.body_regular_weight,
            FontAssetSlot::BodyBold => self.body_bold_weight,
            FontAssetSlot::BodyItalic => self.body_italic_weight,
            FontAssetSlot::BodyBoldItalic => self.body_bold_italic_weight,
            FontAssetSlot::MonoRegular => self.mono_regular_weight,
        }
    }

    /// Pin if set, otherwise [`FontAssetSlot::default_weight`].
    #[must_use]
    pub fn effective_weight(&self, slot: FontAssetSlot) -> u16 {
        self.slot_weight(slot).unwrap_or(slot.default_weight())
    }

    /// Caller-supplied bytes for `slot`, without variable-font sharing.
    #[must_use]
    pub fn slot_bytes(&self, slot: FontAssetSlot) -> Option<&[u8]> {
        match slot {
            FontAssetSlot::BodyRegular => self.body_regular.as_deref(),
            FontAssetSlot::BodyBold => self.body_bold.as_deref(),
            FontAssetSlot::BodyItalic => self.body_italic.as_deref(),
            FontAssetSlot::BodyBoldItalic => self.body_bold_italic.as_deref(),
            FontAssetSlot::MonoRegular => self.mono_regular.as_deref(),
        }
    }

    /// Bytes used to load `slot`: own bytes, or `body_regular` when this is
    /// the bold slot, bold is empty, and regular is a `wght` variable face.
    #[must_use]
    pub fn resolved_bytes(&self, slot: FontAssetSlot) -> Option<&[u8]> {
        if let Some(bytes) = self.slot_bytes(slot) {
            return Some(bytes);
        }
        if slot == FontAssetSlot::BodyBold {
            let regular = self.body_regular.as_deref()?;
            if font_bytes_have_wght(regular) {
                return Some(regular);
            }
        }
        None
    }

    /// Validate all populated slots and weight pins.
    ///
    /// This also protects callers who construct [`FontAssets`] directly instead
    /// of using [`Self::set_slot`].
    ///
    /// # Errors
    /// Returns [`RenderError::InvalidInput`] for the first malformed slot.
    pub fn validate(&self) -> Result<()> {
        for slot in FontAssetSlot::ALL {
            if let Some(bytes) = self.slot_bytes(slot) {
                validate_font_asset(slot, bytes)?;
            }
            if let Some(weight) = self.slot_weight(slot) {
                validate_font_weight(slot, weight)?;
            }
        }
        Ok(())
    }

    fn bytes_mut(&mut self, slot: FontAssetSlot) -> &mut Option<Vec<u8>> {
        match slot {
            FontAssetSlot::BodyRegular => &mut self.body_regular,
            FontAssetSlot::BodyBold => &mut self.body_bold,
            FontAssetSlot::BodyItalic => &mut self.body_italic,
            FontAssetSlot::BodyBoldItalic => &mut self.body_bold_italic,
            FontAssetSlot::MonoRegular => &mut self.mono_regular,
        }
    }

    fn weight_mut(&mut self, slot: FontAssetSlot) -> &mut Option<u16> {
        match slot {
            FontAssetSlot::BodyRegular => &mut self.body_regular_weight,
            FontAssetSlot::BodyBold => &mut self.body_bold_weight,
            FontAssetSlot::BodyItalic => &mut self.body_italic_weight,
            FontAssetSlot::BodyBoldItalic => &mut self.body_bold_italic_weight,
            FontAssetSlot::MonoRegular => &mut self.mono_regular_weight,
        }
    }
}

/// Upper bound on host-supplied font bytes per slot. A font is cloned and
/// subset, so an unbounded blob is an unmetered memory/CPU cost — the same
/// host-supplied-bytes threat the PDF image path already caps. 32 MiB is far
/// larger than any real subsettable OpenType face (even large CJK fonts) yet
/// bounds the worst case.
const MAX_FONT_ASSET_BYTES: usize = 32 * 1024 * 1024;

fn validate_font_asset(slot: FontAssetSlot, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        return Err(RenderError::InvalidInput(format!(
            "{} font bytes must not be empty",
            slot.as_str()
        )));
    }
    if bytes.len() > MAX_FONT_ASSET_BYTES {
        return Err(RenderError::InvalidInput(format!(
            "{} font bytes are {} bytes, over the {MAX_FONT_ASSET_BYTES}-byte limit",
            slot.as_str(),
            bytes.len()
        )));
    }
    let font = text::Font::parse(bytes.to_vec()).map_err(|err| {
        RenderError::InvalidInput(format!(
            "{} font bytes are not a supported TrueType font or CFF1 OpenType font: {err}",
            slot.as_str()
        ))
    })?;
    validate_render_font(slot, &font)?;
    Ok(())
}

/// Admit supported outline formats and metrics without decoding unrelated glyph
/// programs. The strict subsetter checks only the required `.notdef` glyph here;
/// each renderer validates the glyphs it actually subsets or paints later.
pub(crate) fn validate_render_font(slot: FontAssetSlot, font: &text::Font) -> Result<()> {
    font.try_subset_glyphs(&[], &[]).map_err(|err| {
        RenderError::InvalidInput(format!(
            "{} font bytes must contain valid metrics and TrueType glyf outlines or supported CFF1 OpenType outlines for deterministic subsetting: {err}",
            slot.as_str()
        ))
    })?;
    Ok(())
}

fn validate_font_weight(slot: FontAssetSlot, weight: u16) -> Result<()> {
    if !(1..=1000).contains(&weight) {
        return Err(RenderError::InvalidInput(format!(
            "{} font-weight {weight} is out of range; CSS font-weight is 1..=1000",
            slot.as_str()
        )));
    }
    Ok(())
}

fn font_bytes_have_wght(bytes: &[u8]) -> bool {
    text::Font::parse(bytes.to_vec())
        .ok()
        .is_some_and(|font| font.instance_bounds(*b"wght").is_some())
}

/// Parse host font bytes and, when they carry a `wght` axis, instance at
/// `weight`. Static faces are returned unchanged (the pin is ignored), while
/// a failed variable instance is an error rather than default-weight output.
pub(crate) fn instance_host_font(
    slot: FontAssetSlot,
    bytes: &[u8],
    weight: u16,
) -> Result<text::Font> {
    let font = text::Font::parse(bytes.to_vec()).map_err(|err| {
        RenderError::InvalidInput(format!(
            "{} font bytes are not a supported TrueType font or CFF1 OpenType font: {err}",
            slot.as_str()
        ))
    })?;
    validate_render_font(slot, &font)?;
    instance_render_font(slot, font, weight)
}

/// Consume an already parsed face so admission and actual loading share the
/// same variable-font failure policy without parsing its bytes again.
pub(crate) fn instance_render_font(
    slot: FontAssetSlot,
    font: text::Font,
    weight: u16,
) -> Result<text::Font> {
    if font.instance_bounds(*b"wght").is_none() {
        return Ok(font);
    }
    font.instance(f32::from(weight)).ok_or_else(|| {
        RenderError::InvalidInput(format!(
            "font_instance: {} font cannot be instantiated at font-weight {weight}; \
             its variation data, resulting outlines or metrics are invalid or exceed supported limits; \
             supply a supported variable font or a prepared static face",
            slot.as_str()
        ))
    })
}

/// Authoring profile for Markdown parsing and rendering (ryu4.4).
///
/// Without an explicit profile every supported syntax renders. An explicit
/// [`Profile::CommonMarkGfm`] renders exactly the dialect GitHub renders:
/// definition lists keep their literal paragraph text instead of becoming
/// structure, and page-break comments retain ordinary HTML-comment behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// CommonMark + GitHub Flavored Markdown as GitHub renders it: tables,
    /// task lists, strikethrough, autolinks, footnotes and alerts.
    #[default]
    CommonMarkGfm,
    /// GFM-Plus: GitHub's dialect plus definition lists and standalone
    /// `<!-- pagebreak -->` comments that request a printed page boundary.
    GfmPlus,
}

/// Apply an authoring profile to a parsed document. `None` and
/// [`Profile::GfmPlus`] retain extensions and promote standalone
/// `<!-- pagebreak -->` HTML comment blocks to [`Block::PageBreak`].
/// [`Profile::CommonMarkGfm`] preserves ordinary comment behavior and turns
/// definition lists back into paragraphs (`Term` then `: definition` lines).
/// Host-created page breaks are retained in every profile. The source AST
/// stays unchanged, and the result is borrowed when nothing changes.
///
/// This AST-only fallback cannot reconstruct source delimiters that crossed
/// definition-list terms and definitions. When source is available, use
/// [`parse_markdown_with_profile`] to select the grammar before parsing.
#[must_use]
pub fn apply_profile(doc: &Document, profile: Option<Profile>) -> std::borrow::Cow<'_, Document> {
    match apply_profile_to_blocks(&doc.blocks, profile) {
        std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(doc),
        std::borrow::Cow::Owned(blocks) => std::borrow::Cow::Owned(Document { blocks }),
    }
}

/// The same borrowed authoring pass for hosts rendering an HTML block slice.
pub(crate) fn apply_profile_to_blocks(
    blocks: &[Block],
    profile: Option<Profile>,
) -> std::borrow::Cow<'_, [Block]> {
    use crate::ast::{Block, Inline};
    fn has_changes(blocks: &[Block], commonmark: bool) -> bool {
        blocks.iter().any(|block| match block {
            Block::DefinitionList(_) => commonmark,
            Block::HtmlBlock(html) => !commonmark && parse::is_page_break_marker(html),
            Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                has_changes(inner, commonmark)
            }
            Block::List(list) => list
                .items
                .iter()
                .any(|item| has_changes(&item.blocks, commonmark)),
            _ => false,
        })
    }
    fn transform(blocks: &[Block], commonmark: bool) -> Vec<Block> {
        let mut out = Vec::with_capacity(blocks.len());
        for block in blocks {
            match block {
                Block::DefinitionList(items) if commonmark => {
                    for item in items {
                        let mut inlines = Vec::new();
                        for (index, term) in item.terms.iter().enumerate() {
                            if index > 0 {
                                inlines.push(Inline::SoftBreak);
                            }
                            inlines.extend(term.iter().cloned());
                        }
                        for definition in &item.definitions {
                            inlines.push(Inline::SoftBreak);
                            inlines.push(Inline::Text(": ".to_string()));
                            inlines.extend(definition.iter().cloned());
                        }
                        out.push(Block::Paragraph(inlines));
                    }
                }
                Block::HtmlBlock(html) if !commonmark && parse::is_page_break_marker(html) => {
                    out.push(Block::PageBreak);
                }
                Block::BlockQuote(inner) => {
                    out.push(Block::BlockQuote(transform(inner, commonmark)))
                }
                Block::FootnoteDefinition { id, blocks } => out.push(Block::FootnoteDefinition {
                    id: id.clone(),
                    blocks: transform(blocks, commonmark),
                }),
                Block::List(list) => {
                    let mut list = list.clone();
                    for item in &mut list.items {
                        item.blocks = transform(&item.blocks, commonmark);
                    }
                    out.push(Block::List(list));
                }
                other => out.push(other.clone()),
            }
        }
        out
    }
    let commonmark = profile == Some(Profile::CommonMarkGfm);
    if !has_changes(blocks, commonmark) {
        return std::borrow::Cow::Borrowed(blocks);
    }
    std::borrow::Cow::Owned(transform(blocks, commonmark))
}

impl Profile {
    /// Parse profile from string identifier.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "commonmark" | "gfm" | "commonmark-gfm" | "default" => Some(Self::CommonMarkGfm),
            "gfm-plus" | "gfm_plus" | "plus" => Some(Self::GfmPlus),
            _ => None,
        }
    }

    /// Canonical string identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CommonMarkGfm => "commonmark-gfm",
            Self::GfmPlus => "gfm-plus",
        }
    }
}

/// Options for the all-in-one HTML renderer.
#[derive(Debug, Clone, Default)]
pub struct HtmlOptions {
    /// Typography + colour theme used to build the default stylesheet.
    pub theme: Theme,
    /// Optional `<title>`; falls back to the first heading, then "Document".
    pub title: Option<String>,
    /// Optional publication author, emitted as HTML metadata and EPUB creator.
    /// The value is preserved verbatim and escaped for the output format.
    pub author: Option<String>,
    /// A complete replacement stylesheet. When `Some`, it is used verbatim
    /// instead of the generated default theme CSS (user-supplied stylesheets).
    pub custom_css: Option<String>,
    /// When false (default), source HTML passes through the safe-markup sanitizer:
    /// allowed tags and attributes survive; unsafe markup is escaped or removed.
    /// Enable only for trusted input to pass source HTML through unfiltered.
    pub allow_raw_html: bool,
    /// Optional caller-supplied fonts. Missing slots use bundled fonts.
    pub font_assets: FontAssets,
    /// Caller-provided image bytes keyed by the Markdown image destination.
    ///
    /// The HTML renderer emits supported PNG/SVG/JPEG/GIF assets as data URIs
    /// for safe destinations, including supported `data:` image destinations.
    /// Bounded source-carried image data needs no separate asset. Its first
    /// matching explicit binding takes precedence, even if that binding is
    /// invalid; an invalid override does not fall back to the source payload.
    /// Native CLI and browser/WASM callers resolve other image destinations
    /// into explicit byte assets before rendering; the core never fetches
    /// network resources or reads files.
    pub image_assets: Vec<PdfImageAsset>,
    /// Document language tag (e.g. "en", "de", "fr", "es", "nl").
    pub lang: Option<String>,
    /// Markdown authoring profile (e.g. CommonMark/GFM default vs GFM-plus).
    pub profile: Option<Profile>,
    /// Generate a table of contents.
    pub toc: bool,
    /// Maximum heading depth for table of contents (e.g. 1..=6).
    pub toc_depth: Option<u8>,
    /// Font container format for embedded subsets. WOFF1 (the default) and
    /// WOFF2 are byte-deterministic and ~half to a third the bytes of raw TTF subsets.
    pub html_font_format: HtmlFontFormat,
    /// Embed compact subsets by default, or complete fonts to preserve browser
    /// and reader shaping. Complete fonts increase output size. This policy is
    /// independent of PDF font embedding and the HTML font container format.
    pub font_embedding: FontEmbedding,
}

/// Options for the PDF renderer.
#[derive(Debug, Clone, Default)]
pub struct PdfOptions {
    /// Typography + colour theme.
    pub theme: Theme,
    /// Use the shared theme's literal line height and table-cell padding in PDF
    /// measurement, pagination and painting. Disabled by default to preserve the
    /// established compact print layout. When enabled, line height must be
    /// finite and in `1..=4`, and each padding value in `0..=8` em.
    pub use_theme_spacing: bool,
    /// Optional document title metadata.
    pub title: Option<String>,
    /// Optional document author metadata.
    pub author: Option<String>,
    /// Document language tag for hyphenation and metadata (e.g. "en", "de", "fr", "es", "nl").
    pub lang: Option<String>,
    /// Markdown authoring profile (e.g. CommonMark/GFM default vs GFM-plus).
    pub profile: Option<Profile>,
    /// Optional UTC Unix timestamp for deterministic PDF CreationDate/ModDate.
    ///
    /// CLI callers usually populate this from `SOURCE_DATE_EPOCH`; library and
    /// WASM callers pass the value explicitly so the render core never reads
    /// process environment.
    pub metadata_epoch_seconds: Option<u64>,
    /// Raw HTML policy from the shared render surface.
    ///
    /// The PDF writer cannot pass HTML tags through as live markup. It preserves
    /// raw HTML source as visible text so PDF output does not silently drop user
    /// content when Markdown contains inline or block HTML.
    pub allow_raw_html: bool,
    /// Render muted line numbers in fenced code blocks.
    pub code_line_numbers: bool,
    /// Render running page numbers in the bottom margin of PDF pages.
    pub page_numbers: bool,
    /// Link each footnote's superscript label back to its first linked citation.
    ///
    /// Uses the citation's actual final page and position, including citations
    /// inside notes and notes moved to the trailing Notes section. Unreferenced
    /// notes have no return destination. Default false preserves existing output.
    pub footnote_backlinks: bool,
    /// Continue long footnotes across physical page feet.
    ///
    /// The first fragment stays with its citation; remaining fragments can
    /// continue onto later pages, including note-only pages after the body.
    /// Supports paragraphs, ordinary code, headings, definition lists, tables,
    /// lists and quotations, including inline formulas and images in prose.
    /// Standalone figures, display formulas and compiled diagrams remain whole;
    /// galleries can continue between complete figures without shrinking them.
    /// Tables keep complete rows with repeated headers; headings keep their
    /// wrapped text, underline and first subject within their source container.
    /// Definition terms stay with their first description row. Each atomic
    /// group must fit a note-only page with its measured painted bounds.
    /// Other blocks and unreferenced notes retain existing indivisible-note
    /// and full-fidelity endnote handling.
    /// Default false preserves indivisible page notes and existing output.
    /// Supports greedy, optimal and strict pagination, with an optional baseline
    /// grid. Exact planning selects body boundaries under a fixed note policy:
    /// prefer 40% of usable page height, capped by space left after the body;
    /// reserve new first fragments before extending pending notes in FIFO order.
    /// Mandatory first fragments may exceed that share if the complete page fits.
    /// Note-only tails use the full usable page height. Exact planning retains
    /// hard body and semantic note keeps, and requires two measured rows in
    /// every split note-prose fragment and its remaining tail. Whole one-line
    /// paragraphs remain legal; three-line paragraphs stay together. Greedy
    /// continuation also retains note-prose minima and semantic keeps. Body
    /// paragraph alternatives participate in a
    /// bounded complete selection; a refused optional search retains baseline
    /// shapes and reports its limitation separately from final page boundaries.
    pub split_footnotes: bool,
    /// Optional base body size override, in points (clamped to [6, 24]).
    ///
    /// Scales the whole typographic hierarchy proportionally when no explicit
    /// heading scale is supplied. `None` keeps the theme's 11 pt default.
    pub base_font_size: Option<f32>,
    /// Optional per-step heading ratio (e.g. 1.25 = Major Third, clamped to
    /// [1.05, 2.0]). Rebuilds H1..H6 geometrically around an H1 anchor of
    /// `(24/11) x base_font_size`. `None` keeps the historical ladder.
    pub heading_scale: Option<f32>,
    /// Optional H1 size as a multiple of the body size (clamped to [1, 4];
    /// the historical anchor is 24/11, about 2.18). Without `heading_scale`,
    /// H2..H5 fall geometrically from H1 to H6 = body. See
    /// [`crate::theme::TypeScale::resolve_with_h1`]. `None` keeps the ladder.
    pub h1_scale: Option<f32>,
    /// Optional nominal table cell size override, in points
    /// (clamped to [5, base]). Adaptive table scaling still applies on top.
    pub table_font_size: Option<f32>,
    /// Caller-provided image bytes keyed by the Markdown image destination.
    ///
    /// The render core never fetches network resources or reads files. Native
    /// CLI and browser/WASM callers resolve image destinations into explicit
    /// byte assets before rendering. Unsupported or missing assets fall back to
    /// visible alt text in PDF output.
    pub image_assets: Vec<PdfImageAsset>,
    /// Optional caller-supplied fonts. Missing slots use bundled fonts.
    pub font_assets: FontAssets,
    /// Generate a table of contents.
    pub toc: bool,
    /// Maximum heading depth for table of contents (e.g. 1..=6).
    pub toc_depth: Option<u8>,
    /// Optional target page count budget. When set to `Some(N)`, the PDF engine
    /// runs a micro-typographic solver to fit the document into at most N pages.
    pub fit_to_pages: Option<usize>,
    /// Opt-in microtypography for justified body paragraphs (bead 544o):
    /// optical-margin protrusion via the precomputed per-box hooks in
    /// `layout` (docs/MICROTYPOGRAPHY.md). DISABLED by default — default
    /// output stays byte-identical.
    pub microtype: crate::layout::MicrotypeOptions,
    /// Enable gradual adjacent demerits (Verna, DocEng '25) in the Knuth-Plass
    /// line breaker for justified paragraphs: replaces the coarse 4-class
    /// binary fitness check with a linear penalty proportional to the
    /// fine-grained spacing-ratio difference between consecutive lines.
    /// Default false — classic KP behavior, byte-identical output. See
    /// docs/MICROTYPOGRAPHY.md for the quality metrics this improves.
    pub gradual_demerits: bool,
    /// Enable river-seed demerits in the Knuth-Plass line breaker: penalize
    /// break candidates whose previous line's last inter-word space aligns
    /// horizontally (within 1% of the measure) with a space in the candidate
    /// line — the two-line seed of a vertical whitespace channel ("river").
    /// Default false — classic behavior, byte-identical output.
    pub river_penalty: bool,
    /// Set body paragraphs flush left with a ragged right edge instead of
    /// justifying them. The Knuth-Plass breaker still chooses every break for
    /// the whole paragraph, scoring each line's shortfall from the measure so
    /// the rag stays even, and dictionary hyphenation stays on. Microtype
    /// (protrusion and expansion) and gradual demerits act only on justified
    /// lines, so they have no effect here; river demerits still apply.
    /// Headings, table cells and code were already ragged. Default false —
    /// justified body text, byte-identical output.
    pub ragged_right: bool,
    /// Opt-in document-wide page planning with widow/orphan, heading, and
    /// short-caption/list-introduction keep rules.
    /// Eligible ordinary paragraphs offer measured shapes with one fewer or
    /// one additional line at the same width and font size. Their actual
    /// line-breaking costs join the page costs in a bounded search; unsupported
    /// shapes or exhausted searches retain the original layout. See
    /// `docs/JOINT_PAGINATION.md` for admission limits. Default false.
    pub optimal_pagination: bool,
    /// Require the exact page planner's hard constraints for the final measured
    /// body lines and continued-note prose. Implies [`Self::optimal_pagination`]; failure returns
    /// [`RenderError::Pagination`] before PDF emission instead of using a weaker
    /// fallback. Default false preserves best-effort rendering.
    ///
    /// The guarantee covers supported paragraph split minima, heading keeps,
    /// list labels kept with their own first body fragment,
    /// definition terms and aliases kept with their first description fragment,
    /// short captions/list introductions kept with their first legal subject
    /// fragment, forced breaks and forbidden table/hyphen splits. Inferred
    /// caption keeps cover complete 1–3-line paragraphs in the same quote/list
    /// item; they may enter a child list and never override an explicit break.
    /// With [`Self::split_footnotes`], every split note-prose fragment and its
    /// remaining paragraph tail contain at least two measured rows; whole
    /// one-line paragraphs remain legal and existing semantic keeps still apply.
    /// It does not require exhaustive paragraph alternatives, enforce every soft
    /// layout preference, or guarantee universal glyph-ink containment. Limited
    /// optional paragraph alternatives are allowed when the final fixed-layout
    /// page plan is exact.
    /// An explicit [`Self::fit_to_pages`] request retains its bounded search,
    /// but only exact candidate plans count toward its page target.
    pub strict_pagination: bool,
    /// Enable multi-objective (Pareto) line breaking (Holkner): track bounded
    /// fronts of non-dominated states over two demerit dimensions (structure:
    /// badness/fitness/rivers/overflow; hyphenation: break penalties and
    /// flagged-flag adjacency) instead of a single scalar winner. The final
    /// pick remains min-scalar, but paths that trade structure against
    /// hyphenation survive the search. Default false — byte-identical.
    pub pareto_line_breaking: bool,
    /// Opt-in running page chrome: left/center/right text in the header and
    /// footer margin bands, with `{page}`, `{pages}`, `{title}`, `{author}`
    /// and `{date}` tokens. The default (all slots empty) draws nothing, so
    /// default output stays byte-identical. See [`PdfRunningContent`].
    pub running: PdfRunningContent,
}

/// Running page chrome for PDF output (header and footer bands).
///
/// Chrome is painted in the existing page margins after pagination. It never
/// changes layout, pagination or the tagged reading order: each band is a
/// `/Artifact` of type `/Pagination`. Text is one line in the body face at
/// 9/11 of the body size, drawn in the muted ink; a slot that is too wide is
/// shortened with an ellipsis. A band that does not fit inside its margin is a
/// render error (increase the margin or drop the band) rather than overlapping
/// body text.
///
/// Slot templates are plain text with a closed token set. Unknown `{tokens}`
/// stay literal:
///
/// | Token | Value |
/// |---|---|
/// | `{page}` | 1-based physical page number |
/// | `{pages}` | total page count |
/// | `{title}` | [`PdfOptions::title`], else the first heading, else empty |
/// | `{chapter}` | H1 owning this page's first body heading, or the carried chapter |
/// | `{section}` | first body heading beginning on this page, or the carried section |
/// | `{author}` | [`PdfOptions::author`], else empty |
/// | `{date}` | [`PdfOptions::metadata_epoch_seconds`] as `YYYY-MM-DD` (UTC), else empty |
///
/// `{date}` never reads the clock: library and WASM callers pass the epoch
/// explicitly, native publication reads `SOURCE_DATE_EPOCH`, and native
/// verification accepts `--metadata-epoch-seconds`.
///
/// Chapter and section titles come from the final paginated body. Later headings
/// on a page take effect on the next page; continuation pages retain the last
/// complete heading title. Generated contents/Notes headings and headings inside
/// footnotes do not change this context. Before a body heading or H1 occurs, the
/// corresponding token is empty. Heading text is literal, never another template.
///
/// [`PdfOptions::page_numbers`] is sugar for `footer.center = "{page}"` when
/// `footer.center` is empty; an explicit `footer.center` wins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfRunningContent {
    /// Band drawn in the top margin.
    pub header: PdfRunningBand,
    /// Band drawn in the bottom margin.
    pub footer: PdfRunningBand,
    /// Leave physical page 1 bare (no header, footer, rules or page-number
    /// sugar). Default false.
    pub skip_first_page: bool,
}

impl PdfRunningContent {
    /// True when neither band draws anything.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.header.is_empty() && self.footer.is_empty()
    }
}

/// One running band: three text slots, an optional hairline rule, and one
/// decorative image resolved from [`PdfOptions::image_assets`].
///
/// An empty string and `None` are equivalent for a slot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfRunningBand {
    /// Left-aligned slot template.
    pub left: Option<String>,
    /// Centered slot template.
    pub center: Option<String>,
    /// Right-aligned slot template.
    pub right: Option<String>,
    /// Hairline across the content width: under the header text, or over the
    /// footer text. Default false.
    pub rule: bool,
    /// Decorative image in the margin band. Its destination must resolve to a
    /// supported host-supplied asset; requested images never silently disappear.
    pub image: Option<PdfRunningImage>,
}

impl PdfRunningBand {
    /// True when the band has no non-empty slot, rule, or image.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.rule
            && self.image.is_none()
            && [&self.left, &self.center, &self.right]
                .into_iter()
                .all(|slot| slot.as_deref().is_none_or(str::is_empty))
    }
}

/// A decorative running image. The core never fetches or reads its destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfRunningImage {
    /// Destination key in [`PdfOptions::image_assets`], matched like body images.
    pub dest: String,
    /// Side of the band. Text on that side starts after the image and a gap.
    pub position: PdfRunningImagePosition,
    /// Requested positive height in points. `None` uses 0.75 times the band
    /// text size. Height is reduced, preserving aspect ratio, to fit the
    /// existing margin and leave room for any neighboring text.
    pub height_pt: Option<u16>,
}

/// Horizontal placement of a decorative running image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PdfRunningImagePosition {
    #[default]
    Left,
    Right,
}

impl PdfOptions {
    /// All layout consumers must use the same effective pagination request.
    pub(crate) const fn requests_optimal_pagination(&self) -> bool {
        self.optimal_pagination || self.strict_pagination
    }

    /// Effective materialized [`TypeScale`](crate::theme::TypeScale) after
    /// applying this render's typography overrides.
    #[must_use]
    pub fn type_scale(&self) -> crate::theme::TypeScale {
        crate::theme::TypeScale::resolve_with_h1(
            self.base_font_size,
            self.heading_scale,
            self.table_font_size,
            self.h1_scale,
        )
    }
}

/// Image bytes supplied by a host for PDF/HTML rendering.
///
/// `destination` is matched against the Markdown image destination after
/// trimming ASCII/Unicode whitespace. The first matching asset wins, keeping
/// behavior deterministic even if a caller accidentally supplies duplicates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfImageAsset {
    pub destination: String,
    pub bytes: Vec<u8>,
}

impl PdfImageAsset {
    /// Construct a PDF image asset keyed by a Markdown image destination.
    #[must_use]
    pub fn new(destination: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            destination: destination.into(),
            bytes: bytes.into(),
        }
    }
}

/// Parse Markdown source into the document AST.
#[must_use]
pub fn parse(src: &str) -> Document {
    parse::parse_document(src)
}

/// Parse Markdown source into the document AST (alias of [`parse`]).
#[must_use]
pub fn parse_markdown(src: &str) -> Document {
    parse::parse_document(src)
}

/// Parse source using an authoring profile before assigning block ownership or
/// resolving inline delimiters. `None` and [`Profile::GfmPlus`] retain the
/// default extensions. [`Profile::CommonMarkGfm`] leaves definition-list-shaped
/// text in ordinary paragraphs, including emphasis, code and links spanning
/// physical lines. All nested containers share the same grammar.
///
/// Page-break comments remain source HTML blocks; renderers promote them using
/// [`apply_profile`]. The returned AST remains renderer-independent.
#[must_use]
pub fn parse_markdown_with_profile(src: &str, profile: Option<Profile>) -> Document {
    parse::parse_document_with_profile(src, profile)
}

/// Parse Markdown source into the document AST and collect parser stage timing.
#[must_use]
pub fn parse_markdown_profiled(src: &str) -> ParseProfile {
    parse::parse_document_profiled(src)
}

/// [`parse_markdown_with_profile`] with parser stage timing.
#[must_use]
pub fn parse_markdown_profiled_with_profile(src: &str, profile: Option<Profile>) -> ParseProfile {
    parse::parse_document_profiled_with_profile(src, profile)
}

/// Parse Markdown source into a spanned document with recoverable diagnostics.
///
/// This additive API is for editor/WASM integrations, diagnostics, and
/// conformance tooling. Renderer APIs continue to use [`Document`] directly.
#[must_use]
pub fn parse_markdown_spanned(src: &str) -> SpannedDocument {
    parse::parse_document_spanned(src)
}

/// [`parse_markdown_with_profile`] with exact source spans and recoverable
/// diagnostics from the selected grammar.
#[must_use]
pub fn parse_markdown_spanned_with_profile(src: &str, profile: Option<Profile>) -> SpannedDocument {
    parse::parse_document_spanned_with_profile(src, profile)
}

/// Parse Markdown source into a spanned document and collect parser stage timing.
#[must_use]
pub fn parse_markdown_spanned_profiled(src: &str) -> SpannedParseProfile {
    parse::parse_document_spanned_profiled(src)
}

/// [`parse_markdown_spanned_with_profile`] with parser stage timing.
#[must_use]
pub fn parse_markdown_spanned_profiled_with_profile(
    src: &str,
    profile: Option<Profile>,
) -> SpannedParseProfile {
    parse::parse_document_spanned_profiled_with_profile(src, profile)
}

/// Render an already-parsed document to a complete, self-contained HTML string.
///
/// Use this with [`parse_markdown`] to parse once and render multiple targets
/// (HTML and PDF) from one AST — the document-centric pipeline.
///
/// # Errors
/// Returns [`RenderError::InvalidInput`] when a host-supplied font asset is
/// invalid (empty, over the size limit, or not a supported TrueType/CFF1
/// OpenType face), a requested variable instance cannot be produced, or a
/// used glyph cannot be subset deterministically without losing its ink.
pub fn render_html_document(doc: &Document, opts: &HtmlOptions) -> Result<String> {
    opts.font_assets.validate()?;
    html::validate_font_usage(doc, opts)?;
    Ok(html::render(doc, opts))
}

/// Render an already-parsed document directly to a byte writer.
///
/// Output is byte-identical to [`render_html_document`], but its full HTML
/// buffer is never retained. Paragraphs, ordinary tables, code fences, lists
/// and notes emit through a 64 KiB buffer, including a single enormous block.
/// The AST, stylesheet and document-wide indexes remain resident. Specialized
/// renderers can still buffer an individual diagram, formula, image, sanitized
/// HTML run or financial cell; some language lexers retain a token vector.
/// Use a buffered writer for a file or socket. Returns the number of bytes
/// written; does not flush the writer.
///
/// # Errors
/// Performs the same font validation as [`render_html_document`] before
/// writing. Writer failures return [`RenderError::Io`]; the sink can contain
/// a partial document, so publish file output only after a successful render.
pub fn render_html_document_to_writer<W: std::io::Write + ?Sized>(
    doc: &Document,
    opts: &HtmlOptions,
    writer: &mut W,
) -> Result<usize> {
    opts.font_assets.validate()?;
    html::validate_font_usage(doc, opts)?;
    Ok(html::render_to_writer(doc, opts, writer)?)
}

/// Render an already-parsed document to optimized PDF bytes.
///
/// # Errors
/// Returns [`RenderError::InvalidInput`] when a host-supplied font asset is
/// invalid (empty, over the size limit, or not a subsettable TrueType/CFF1 face);
/// a requested variable instance cannot be produced; otherwise propagates
/// renderer errors. The HTML and PDF renderers share this one AST.
pub fn render_pdf_document(doc: &Document, opts: &PdfOptions) -> Result<Vec<u8>> {
    render_pdf_document_emitted(doc, opts, PdfEmitOptions::default())
}

/// Render a document to PDF with an explicit page-emission mode.
///
/// [`PdfPageEmission::Chunked`] is the production writer: it paginates, draws,
/// and compresses one page at a time. [`PdfPageEmission::Monolithic`] holds
/// every placed page until the object write and exists so tests can prove the
/// two paths emit identical bytes.
///
/// # Errors
/// See [`render_pdf_document`]. [`PdfEmitOptions::max_retained_bytes`] also
/// returns [`RenderError::InvalidInput`] with a `pdf_heap_ceiling:` prefix.
pub fn render_pdf_document_emitted(
    doc: &Document,
    opts: &PdfOptions,
    emit: PdfEmitOptions,
) -> Result<Vec<u8>> {
    opts.font_assets.validate()?;
    if let Some(rendered) =
        book::render_document_note_links(doc, opts, PdfASettings::OFF, emit, false, false)?
    {
        return Ok(rendered.bytes);
    }
    let doc = transform_footnotes_for_pdf(doc, opts);
    pdf::render_prepared_with_emit(&doc, opts, PdfASettings::OFF, emit)
}

/// Render PDF bytes together with the actual pagination strategy and any
/// bounded-search or infeasibility fallback that affected this render.
///
/// Uses the same transforms, fitting, layout, and writer as
/// [`render_pdf_document`]. `ExactHeight` applies to final measured lines;
/// paragraph-alternative admission and selection are reported separately.
/// Reports do not read clocks or change emitted bytes.
///
/// # Errors
/// See [`render_pdf_document_emitted`].
pub fn render_pdf_document_reported(
    doc: &Document,
    opts: &PdfOptions,
    emit: PdfEmitOptions,
) -> Result<PdfRenderReport> {
    opts.font_assets.validate()?;
    if let Some(rendered) =
        book::render_document_note_links(doc, opts, PdfASettings::OFF, emit, false, false)?
    {
        return Ok(PdfRenderReport {
            bytes: rendered.bytes,
            pagination: rendered.pagination,
        });
    }
    let doc = transform_footnotes_for_pdf(doc, opts);
    pdf::render_prepared_reported(&doc, opts, PdfASettings::OFF, emit)
}

/// Convenience wrapper over [`parse_markdown_with_profile`] +
/// [`render_pdf_document_reported`], using the render options' authoring profile.
///
/// # Errors
/// See [`render_pdf_document_reported`].
pub fn render_pdf_reported(src: &str, opts: &PdfOptions) -> Result<PdfRenderReport> {
    render_pdf_document_reported(
        &parse_markdown_with_profile(src, opts.profile),
        opts,
        PdfEmitOptions::default(),
    )
}

/// Render a parsed document and collect fidelity warnings from that exact PDF.
///
/// Uses the same profile selection, footnote preparation, fitting and writer as
/// [`render_pdf_document`]. Diagnostics reuse the loaded fonts and final lines;
/// they do not repeat layout or page fitting. The returned bytes and pagination
/// are unchanged by diagnostic collection. Explicit archival and emission
/// settings cover ordinary PDF, PDF/A, chunked and monolithic output.
///
/// [`render_warnings`] remains available as a standalone inspection API when
/// PDF bytes are not needed. Consumers publishing a PDF should use this result
/// so warnings describe the content and options actually rendered.
///
/// # Errors
/// See [`render_pdf_document_emitted`] and [`render_pdf_document_pdfa`].
pub fn render_pdf_document_with_diagnostics(
    doc: &Document,
    opts: &PdfOptions,
    pdf_a: PdfASettings,
    emit: PdfEmitOptions,
) -> Result<PdfRenderOutput> {
    opts.font_assets.validate()?;
    if pdf_a.strict {
        validate_doc_pdfa_strict(doc)?;
    }
    if let Some(rendered) = book::render_document_note_links(doc, opts, pdf_a, emit, false, true)? {
        return Ok(PdfRenderOutput {
            bytes: rendered.bytes,
            pagination: rendered.pagination,
            warnings: rendered.warnings,
        });
    }
    let doc = transform_footnotes_for_pdf(doc, opts);
    pdf::render_prepared_with_diagnostics(&doc, opts, pdf_a, emit)
}

/// Render Markdown to PDF bytes and diagnostics using default page emission.
///
/// # Errors
/// See [`render_pdf_document_with_diagnostics`].
pub fn render_pdf_with_diagnostics(src: &str, opts: &PdfOptions) -> Result<PdfRenderOutput> {
    render_pdf_document_with_diagnostics(
        &parse_markdown_with_profile(src, opts.profile),
        opts,
        PdfASettings::OFF,
        PdfEmitOptions::default(),
    )
}

/// Convenience wrapper over [`parse_markdown_with_profile`] +
/// [`render_pdf_document_emitted`], using the render options' authoring profile.
///
/// # Errors
/// See [`render_pdf_document_emitted`].
pub fn render_pdf_emitted(src: &str, opts: &PdfOptions, emit: PdfEmitOptions) -> Result<Vec<u8>> {
    render_pdf_document_emitted(&parse_markdown_with_profile(src, opts.profile), opts, emit)
}

/// Render a document to PDF with PDF/A-2b identification (XMP + sRGB
/// OutputIntent). [`PdfASettings::OFF`] is identical to [`render_pdf_document`].
///
/// # Errors
/// See [`render_pdf_document`]. Strict mode also returns
/// [`RenderError::InvalidInput`] with a `pdf_a_*` code for constructs PDF/A-2b
/// cannot carry (currently `javascript:` and `file:` URI actions).
pub fn render_pdf_document_pdfa(
    doc: &Document,
    opts: &PdfOptions,
    pdf_a: PdfASettings,
) -> Result<Vec<u8>> {
    opts.font_assets.validate()?;
    if pdf_a.strict {
        validate_doc_pdfa_strict(doc)?;
    }
    if let Some(rendered) =
        book::render_document_note_links(doc, opts, pdf_a, PdfEmitOptions::default(), false, false)?
    {
        return Ok(rendered.bytes);
    }
    let doc = transform_footnotes_for_pdf(doc, opts);
    pdf::render_prepared_with_emit(&doc, opts, pdf_a, PdfEmitOptions::default())
}

fn validate_doc_pdfa_strict(doc: &Document) -> Result<()> {
    use crate::ast::{Block, Inline};

    fn check_inlines(inlines: &[Inline]) -> Result<()> {
        for inline in inlines {
            match inline {
                Inline::Link { dest, content, .. } => {
                    crate::pdfa::check_uri_action(crate::pdfa::PdfASettings::a2b_strict(), dest)?;
                    check_inlines(content)?;
                }
                Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strikethrough(c) => {
                    check_inlines(c)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_blocks(blocks: &[Block]) -> Result<()> {
        for block in blocks {
            match block {
                Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
                    check_inlines(inlines)?;
                }
                Block::BlockQuote(b) => check_blocks(b)?,
                Block::List(list) => {
                    for item in &list.items {
                        check_blocks(&item.blocks)?;
                    }
                }
                Block::Table(table) => {
                    for cell in &table.head {
                        check_inlines(cell)?;
                    }
                    for row in &table.rows {
                        for cell in row {
                            check_inlines(cell)?;
                        }
                    }
                }
                Block::FootnoteDefinition { blocks, .. } => {
                    check_blocks(blocks)?;
                }
                Block::DefinitionList(groups) => {
                    for item in groups {
                        for t in &item.terms {
                            check_inlines(t)?;
                        }
                        for d in &item.definitions {
                            check_inlines(d)?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    check_blocks(&doc.blocks)
}

/// Convenience wrapper over [`parse_markdown_with_profile`] +
/// [`render_pdf_document_pdfa`], using the render options' authoring profile.
///
/// # Errors
/// See [`render_pdf_document_pdfa`].
pub fn render_pdf_pdfa(src: &str, opts: &PdfOptions, pdf_a: PdfASettings) -> Result<Vec<u8>> {
    render_pdf_document_pdfa(&parse_markdown_with_profile(src, opts.profile), opts, pdf_a)
}

/// Prepare complete footnote bodies and numbered references for PDF layout.
/// Footnote-free documents are borrowed; only documents that need the
/// transformation allocate a replacement AST. The HTML renderer keeps its
/// own native footnote representation.
fn transform_footnotes_for_pdf<'a>(
    input: &'a impl footnotes::PdfDocumentInput,
    opts: &PdfOptions,
) -> footnotes::PreparedPdfDocument<'a> {
    if input.is_pdf_prepared() {
        return footnotes::for_pdf_paged_with_backlinks(input, opts.footnote_backlinks);
    }
    let doc = input.document();
    match apply_profile(doc, opts.profile) {
        std::borrow::Cow::Borrowed(doc) => match anchors::canonicalize_links(doc) {
            std::borrow::Cow::Borrowed(doc) => {
                footnotes::for_pdf_paged_with_backlinks(doc, opts.footnote_backlinks)
            }
            std::borrow::Cow::Owned(doc) => {
                footnotes::for_pdf_paged_with_backlinks(&doc, opts.footnote_backlinks).into_owned()
            }
        },
        std::borrow::Cow::Owned(doc) => {
            let doc = anchors::canonicalize_links(&doc);
            footnotes::for_pdf_paged_with_backlinks(doc.as_ref(), opts.footnote_backlinks)
                .into_owned()
        }
    }
}

/// Render an already-parsed document to PDF bytes and collect per-stage timing.
///
/// This is intended for benchmarks, optimization beads, and diagnostics. Normal
/// render callers should use [`render_pdf_document`], which does not read clocks
/// or collect stage ledgers. The profiled path applies the exact same
/// document transforms as [`render_pdf_document`] — including
/// [`transform_footnotes_for_pdf`] — so its bytes are byte-for-byte identical
/// to the production entry point (the perf harness asserts this).
///
/// # Errors
/// See [`render_pdf_document`].
pub fn render_pdf_document_profiled(doc: &Document, opts: &PdfOptions) -> Result<PdfProfile> {
    opts.font_assets.validate()?;
    if let Some(rendered) = book::render_document_note_links(
        doc,
        opts,
        PdfASettings::OFF,
        PdfEmitOptions::default(),
        true,
        false,
    )? {
        return Ok(PdfProfile {
            bytes: rendered.bytes,
            stages: rendered.stages,
        });
    }
    let doc = transform_footnotes_for_pdf(doc, opts);
    pdf::render_prepared_profiled(&doc, opts)
}

/// Render Markdown source to a complete, self-contained HTML document string.
///
/// Convenience wrapper over [`parse_markdown_with_profile`] +
/// [`render_html_document`], using the render options' authoring profile.
///
/// # Errors
/// See [`render_html_document`].
pub fn render_html(src: &str, opts: &HtmlOptions) -> Result<String> {
    render_html_document(&parse_markdown_with_profile(src, opts.profile), opts)
}

/// Render Markdown source to optimized PDF bytes.
///
/// Convenience wrapper over [`parse_markdown_with_profile`] +
/// [`render_pdf_document`], using the render options' authoring profile.
///
/// # Errors
/// See [`render_pdf_document`].
pub fn render_pdf(src: &str, opts: &PdfOptions) -> Result<Vec<u8>> {
    render_pdf_document(&parse_markdown_with_profile(src, opts.profile), opts)
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    use super::{
        FontAssetSlot, FontAssets, MAX_FONT_ASSET_BYTES, PdfOptions, VERSION, parse_markdown,
        render_pdf_document_profiled,
    };

    #[test]
    fn version_constant_matches_package_metadata() {
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
        assert!(!VERSION.trim().is_empty());
    }

    #[test]
    fn oversized_font_bytes_are_rejected() {
        // A host-supplied font over the per-slot cap is refused before it is
        // cloned and subset (bounds an unmetered memory/CPU cost).
        let mut assets = FontAssets::default();
        let too_big = vec![0u8; MAX_FONT_ASSET_BYTES + 1];
        assert!(
            assets
                .set_slot(FontAssetSlot::BodyRegular, too_big)
                .is_err(),
            "font bytes over the cap must be rejected"
        );
    }

    #[test]
    fn profiled_pdf_render_validates_font_assets_like_the_normal_path() {
        // The profiled entry point must apply the same font validation (and size
        // cap) as `render_pdf_document`; a directly-constructed FontAssets with
        // invalid bytes bypasses `set_slot`, so the render call is the guard.
        let doc = parse_markdown("# Hi");
        let opts = PdfOptions {
            font_assets: FontAssets {
                body_regular: Some(vec![0u8; 8]),
                ..FontAssets::default()
            },
            ..PdfOptions::default()
        };
        assert!(
            render_pdf_document_profiled(&doc, &opts).is_err(),
            "profiled PDF render must reject invalid host font assets"
        );
    }
}
