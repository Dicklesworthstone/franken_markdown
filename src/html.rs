//! All-in-one HTML emitter: turns the AST into a single self-contained `.html`
//! document with the default theme stylesheet inlined. The default styling is
//! tuned to look like a high-quality Markdown preview (Cursor/GitHub-grade):
//! readable measure and leading, gorgeous tables with subtle striping, elegant
//! blockquotes, and code blocks ready for syntax highlighting.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry};

use crate::ast::{Align, Block, Document, Inline, List, TableSpanCursor};
use crate::fonts::{self, FontStyle};
use crate::highlight::{Span, highlight_supported_into};
use crate::text::Font;
use crate::theme::{CodeColors, Theme, ThemeColors};
use crate::toc::marker_depth as toc_marker_depth;
use crate::{FontAssetSlot, FontAssets, FontEmbedding, HtmlOptions, instance_host_font};

mod data_images;
mod epub_notes;
mod financial_tables;
mod stream;

/// Render a document to a complete HTML5 document string.
#[must_use]
pub fn render(doc: &Document, opts: &HtmlOptions) -> String {
    render_document(doc, opts, false).0
}

/// EPUB keeps the shared renderer's source-owned note identities and adds
/// publication semantics while those identities are still known. The flag
/// tells the XHTML shell whether it needs the EPUB namespace; ordinary HTML
/// and note-free EPUB bodies retain their existing bytes.
pub(crate) fn render_for_epub(doc: &Document, opts: &HtmlOptions) -> (String, bool) {
    render_document(doc, opts, true)
}

fn render_document(doc: &Document, opts: &HtmlOptions, epub_notes: bool) -> (String, bool) {
    let profiled = crate::apply_profile(doc, opts.profile);
    let doc = &*profiled;
    let mut html = String::new();
    let mut state = start_document(
        doc,
        opts,
        &mut html,
        initial_body_capacity(doc.blocks.len()),
    );
    state.epub_notes = epub_notes;
    state.publish_heading_names = !epub_notes;
    render_blocks(&doc.blocks, &mut html, opts, &mut state);
    push_footnotes_section(&mut state, &mut html, opts);
    html.push_str("</main>\n</body>\n</html>\n");
    (html, !state.footnote_order.is_empty())
}

/// Render HTML to a caller-owned byte sink with bounded output buffering.
/// Ordinary blocks stream even when one block is larger than the buffer;
/// specialized renderers may still materialize an individual asset or cell.
/// The writer is not flushed and may contain a prefix if it fails.
pub(crate) fn render_to_writer<W: std::io::Write + ?Sized>(
    doc: &Document,
    opts: &HtmlOptions,
    writer: &mut W,
) -> std::io::Result<usize> {
    let profiled = crate::apply_profile(doc, opts.profile);
    stream::render(&profiled, opts, writer)
}

fn start_document<'a>(
    doc: &'a Document,
    opts: &HtmlOptions,
    html: &mut String,
    body_capacity: usize,
) -> RenderState<'a> {
    let title = opts
        .title
        .clone()
        .or_else(|| first_heading_text(doc))
        .unwrap_or_else(|| "Document".to_string());
    let css = opts
        .custom_css
        .as_deref()
        .map_or_else(|| default_css(doc, opts), sanitize_custom_css);

    let escaped_title = escape_text(&title);
    html.reserve(escaped_title.len() + css.len() + body_capacity);
    let lang = opts.lang.as_deref().unwrap_or("en");
    html.push_str("<!DOCTYPE html>\n<html lang=\"");
    push_escaped_attr(lang, html);
    html.push_str("\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<title>");
    html.push_str(&escaped_title);
    html.push_str("</title>\n");
    if let Some(author) = &opts.author {
        html.push_str("<meta name=\"author\" content=\"");
        push_escaped_attr(author, html);
        html.push_str("\">\n");
    }
    html.push_str("<style>\n");
    html.push_str(&css);
    html.push_str("</style>\n</head>\n<body>\n<main class=\"fmd\">\n");
    let markers = crate::toc::markers(&doc.blocks);
    let needs_toc = opts.toc || markers.any();
    RenderState {
        publish_heading_names: true,
        root_blocks: &doc.blocks,
        automatic_toc: opts.toc && !markers.body,
        toc_entries: if needs_toc {
            collect_toc_entries(&doc.blocks)
        } else {
            Vec::new()
        },
        ..RenderState::default()
    }
}

/// Render a fragment of blocks without the HTML document shell or style tag.
#[must_use]
pub fn render_fragment(blocks: &[Block], opts: &HtmlOptions) -> String {
    render_fragment_inner(blocks, opts, false).0
}

pub(crate) fn render_fragment_inner(
    blocks: &[Block],
    opts: &HtmlOptions,
    retain_diagrams: bool,
) -> (String, crate::interactive::diagrams::Catalog) {
    let profiled = crate::apply_profile_to_blocks(blocks, opts.profile);
    let blocks = profiled.as_ref();
    let mut html = String::with_capacity(initial_body_capacity(blocks.len()));
    let markers = crate::toc::markers(blocks);
    let needs_toc = opts.toc || markers.any();
    let mut state = RenderState {
        retain_diagrams,
        root_blocks: blocks,
        automatic_toc: opts.toc && !markers.body,
        toc_entries: if needs_toc {
            collect_toc_entries(blocks)
        } else {
            Vec::new()
        },
        ..RenderState::default()
    };
    render_blocks(blocks, &mut html, opts, &mut state);
    push_footnotes_section(&mut state, &mut html, opts);
    (html, state.diagrams)
}

/// A document-scoped renderer for hosts which place blocks in their own
/// layout. Keeping the state alive preserves heading collisions, references,
/// and notes across separately rendered blocks. The prefix isolates anchors
/// when two revisions share one HTML document.
pub(crate) struct FragmentRenderer<'a> {
    opts: &'a HtmlOptions,
    state: RenderState<'a>,
}

impl<'a> FragmentRenderer<'a> {
    pub(crate) fn new(blocks: &'a [Block], opts: &'a HtmlOptions, prefix: &'a str) -> Self {
        let markers = crate::toc::markers(blocks);
        let mut entries = if opts.toc || markers.any() {
            collect_toc_entries(blocks)
        } else {
            Vec::new()
        };
        for entry in &mut entries {
            entry.id.insert_str(0, prefix);
        }
        Self {
            opts,
            state: RenderState {
                root_blocks: blocks,
                id_prefix: prefix,
                toc_entries: entries,
                automatic_toc: opts.toc && !markers.body,
                ..RenderState::default()
            },
        }
    }

    pub(crate) fn block(&mut self, block: &Block, out: &mut String) {
        render_block(block, out, self.opts, &mut self.state);
    }

    pub(crate) fn start_inline_block(&mut self, block: &Block, out: &mut String) {
        if let Block::Heading { level, inlines } = block {
            self.state.before_heading(self.opts, out);
            out.push_str("<h");
            push_u64(out, u64::from(*level));
            out.push_str(" id=\"");
            self.state.push_heading_id_from_inlines(inlines, out);
            out.push_str("\">");
        } else {
            out.push_str("<p>");
        }
    }

    pub(crate) fn inline(&mut self, inline: &Inline, out: &mut String) {
        render_inlines(
            std::slice::from_ref(inline),
            out,
            self.opts,
            &mut self.state,
        );
    }

    /// Diff decorations stay inside each original style/link container. URL
    /// admission, revision prefixes and note-link state are the ordinary path.
    pub(crate) fn inline_container(
        &mut self,
        inline: &Inline,
        out: &mut String,
        render_children: impl FnOnce(&mut Self, &mut String),
    ) {
        let (open, close) = match inline {
            Inline::Emphasis(_) => ("<em>", "</em>"),
            Inline::Strong(_) => ("<strong>", "</strong>"),
            Inline::Strikethrough(_) => ("<del>", "</del>"),
            Inline::Link { .. } => ("", ""),
            _ => {
                self.inline(inline, out);
                return;
            }
        };
        out.push_str(open);
        let linked = if let Inline::Link { dest, title, .. } = inline {
            render_link_open(dest, title.as_deref(), out, &mut self.state)
        } else {
            false
        };
        self.inline_scope(out, render_children);
        if linked {
            out.push_str("</a>");
            self.state.in_link = false;
        }
        out.push_str(close);
    }

    /// Keep the ordinary raw-HTML lifetime across decorated sibling leaves.
    pub(crate) fn inline_scope(
        &mut self,
        out: &mut String,
        render_children: impl FnOnce(&mut Self, &mut String),
    ) {
        let saved_base = self.state.raw_html_base;
        let base = self.state.raw_html.depth();
        self.state.raw_html_base = base;
        render_children(self, out);
        self.state.raw_html.close_to(base, out);
        self.state.raw_html_base = saved_base;
    }

    pub(crate) fn inline_fragment(&mut self, inline: &Inline, out: &mut String) {
        render_inlines_body(
            std::slice::from_ref(inline),
            out,
            self.opts,
            &mut self.state,
        );
    }

    pub(crate) fn text(&self, text: &str, out: &mut String) {
        push_text_with_shortcodes(text, out);
    }

    pub(crate) fn end_inline_block(&self, block: &Block, out: &mut String) {
        if let Block::Heading { level, .. } = block {
            out.push_str("</h");
            push_u64(out, u64::from(*level));
            out.push_str(">\n");
        } else {
            out.push_str("</p>\n");
        }
    }

    pub(crate) fn has_note_reference(&self, id: &str) -> bool {
        self.state.footnote_numbers.contains_key(id)
    }

    pub(crate) fn finish(mut self, out: &mut String) {
        push_footnotes_section(&mut self.state, out, self.opts);
    }
}

pub(crate) fn stylesheet(doc: &Document, opts: &HtmlOptions) -> String {
    opts.custom_css
        .as_deref()
        .map_or_else(|| default_css(doc, opts), sanitize_custom_css)
}

/// Checked publication refuses failed variable instances and used glyphs it
/// cannot subset faithfully. The longstanding infallible HTML helpers retain their
/// compatible full-font fallback; native and browser publishers use this
/// admission before producing bytes.
pub(crate) fn validate_font_usage(doc: &Document, opts: &HtmlOptions) -> crate::Result<()> {
    let subset = opts.custom_css.is_none() && opts.font_embedding == FontEmbedding::Subset;
    validate_fonts(subset.then_some(doc), opts)
}

/// Editable HTML embeds complete faces, including styles absent from the
/// initial source. It still must produce every selected variable instance.
pub(crate) fn validate_editable_font_usage(opts: &HtmlOptions) -> crate::Result<()> {
    validate_fonts(None, opts)
}

fn validate_fonts(subset_doc: Option<&Document>, opts: &HtmlOptions) -> crate::Result<()> {
    let mut usage = None;
    for slot in FontAssetSlot::ALL {
        let Some(bytes) = opts.font_assets.resolved_bytes(slot) else {
            continue;
        };
        let font = Font::parse(bytes.to_vec()).map_err(|err| {
            crate::RenderError::InvalidInput(format!(
                "html_cff_font: {} font could not be parsed: {err}",
                slot.as_str()
            ))
        })?;
        let font = if font.instance_bounds(*b"wght").is_some() {
            // Reuse this already parsed face. A failed pin must not reach the
            // infallible stylesheet helper's original-font fallback, including
            // Full embedding and the regular face's inherited bold weight.
            crate::instance_render_font(slot, font, opts.font_assets.effective_weight(slot))?
        } else {
            font
        };
        let Some(doc) = subset_doc else {
            continue;
        };
        let usage = usage.get_or_insert_with(|| {
            let profiled = crate::apply_profile(doc, opts.profile);
            let mut usage = collect_font_usage(&profiled);
            usage.add_stability_seed();
            usage
        });
        let chars = match slot {
            FontAssetSlot::BodyRegular => &usage.body_regular,
            FontAssetSlot::BodyBold => &usage.body_bold,
            FontAssetSlot::BodyItalic => &usage.body_italic,
            FontAssetSlot::BodyBoldItalic => &usage.body_bold_italic,
            FontAssetSlot::MonoRegular => &usage.mono,
        };
        if !chars.is_empty() {
            let kind = if font.has_glyf_outlines() {
                "truetype"
            } else {
                "cff"
            };
            font.try_subset(&chars.to_chars()).map_err(|err| {
                crate::RenderError::InvalidInput(format!(
                    "html_{kind}_font: {} font subsetting failed: {err}",
                    slot.as_str()
                ))
            })?;
        }
    }
    Ok(())
}

/// An editor can introduce glyphs and styles absent from its initial source.
/// Retain complete validated faces, using the same weight instancing and font
/// container encoders as ordinary HTML instead of initial-document subsets.
pub(crate) fn editable_stylesheet(opts: &HtmlOptions) -> String {
    let mut css = String::new();
    let mut woff = crate::compress::ZlibCompressScratch::new();
    let mut woff2 = crate::brotli::BrotliCompressScratch::new();
    for (family, style, weight, face) in [
        (
            "FMD Body",
            "normal",
            "400",
            body_font_face(&opts.font_assets, opts.theme.font, FontStyle::Regular),
        ),
        (
            "FMD Body",
            "normal",
            "700",
            body_font_face(&opts.font_assets, opts.theme.font, FontStyle::Bold),
        ),
        (
            "FMD Body",
            "italic",
            "400",
            body_font_face(&opts.font_assets, opts.theme.font, FontStyle::Italic),
        ),
        (
            "FMD Body",
            "italic",
            "700",
            body_font_face(&opts.font_assets, opts.theme.font, FontStyle::BoldItalic),
        ),
        (
            "FMD Mono",
            "normal",
            "400",
            mono_font_face(&opts.font_assets, FontStyle::Regular),
        ),
    ] {
        let bytes = if let Some(pin) = face.instance_weight {
            instance_host_font(face.slot, face.bytes, pin)
                .map_or_else(|_| face.bytes.to_vec(), |font| font.as_sfnt().to_vec())
        } else {
            face.bytes.to_vec()
        };
        push_font_payload(
            &mut css,
            family,
            style,
            weight,
            &bytes,
            opts.html_font_format,
            &mut woff,
            &mut woff2,
        );
    }
    // Editors must accept CJK entered after their initial Latin-only source.
    // Keep the complete optional face; snapshots below remain document-subset.
    let has_cjk = if let Some(bytes) = fonts::cjk_bytes() {
        push_font_payload(
            &mut css,
            "FMD CJK",
            "normal",
            "400",
            bytes,
            opts.html_font_format,
            &mut woff,
            &mut woff2,
        );
        true
    } else {
        false
    };
    if let Some(custom) = &opts.custom_css {
        css.push_str(&sanitize_custom_css(custom));
        css
    } else {
        default_css_with_fonts(
            opts,
            EmbeddedFontCss {
                css,
                has_body: true,
                has_mono: true,
                has_cjk,
            },
        )
    }
}

/// Make caller-supplied CSS safe to inline in a raw-text `<style>` element.
///
/// The HTML tokenizer ends a `<style>` element at the first case-insensitive
/// `</style` regardless of CSS syntax, so a stylesheet containing
/// `</style><script>…` would break out into live script. `</` inside a `<style>`
/// can never be meaningful CSS except inside a string, where CSS treats `\/` as a
/// plain `/`; inserting that backslash keeps the stylesheet's meaning while the
/// byte sequence is no longer an HTML end tag.
fn sanitize_custom_css(css: &str) -> String {
    if !css
        .as_bytes()
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"</style"))
    {
        return css.to_string();
    }
    let lower = css.to_ascii_lowercase();
    if !lower.contains("</style") {
        return css.to_string();
    }
    let lower_bytes = lower.as_bytes();
    let mut out = String::with_capacity(css.len() + 8);
    let mut i = 0;
    while i < css.len() {
        if lower_bytes.get(i..i + 7) == Some(b"</style") {
            // Insert a CSS-harmless backslash after `<`, keeping the original
            // casing of `/style` intact.
            out.push('<');
            out.push('\\');
            out.push_str(&css[i + 1..i + 7]);
            i += 7;
        } else {
            let ch = css[i..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub(crate) fn first_heading_text(doc: &Document) -> Option<String> {
    crate::safe_html::first_heading_text(doc, |inlines| Some(inlines_to_plain(inlines)))
}

/// One TOC row: heading level, plain text, and the anchor id the heading
/// will receive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TocEntry {
    pub level: u8,
    pub text: String,
    pub id: String,
}

#[derive(Default)]
struct RenderState<'a> {
    retain_diagrams: bool,
    diagrams: crate::interactive::diagrams::Catalog,
    /// Namespace for renderer-owned anchors when composing complete documents.
    id_prefix: &'a str,
    /// A Markdown link owns its complete label, including nested note marks.
    /// HTML forbids another anchor inside that label.
    in_link: bool,
    /// Keys are every emitted heading id. Values are the next suffix to try
    /// when that same id text later appears as a heading's base slug.
    heading_id_suffixes: HashMap<String, usize>,
    /// Root blocks of this render call — the source of the lazy
    /// footnote-definition walk (see `ensure_footnote_defs`).
    root_blocks: &'a [Block],
    /// GFM footnotes indexed by borrowed source id; the first definition wins.
    /// Filled lazily at the first footnote reference; reference-free documents
    /// never pay the walk. Numbering still follows first-reference order.
    footnote_defs: BTreeMap<&'a str, &'a [Block]>,
    /// Whether the footnote-definition walk has run (`footnote_defs` valid).
    footnote_defs_scanned: bool,
    /// Footnote numbers by first-reference appearance (render-time assignment).
    footnote_numbers: BTreeMap<String, usize>,
    /// Footnote ids in number order (insertion order of first reference).
    footnote_order: Vec<String>,
    /// EPUB semantics are opt-in at the publication boundary, never inferred
    /// from authored classes, hrefs, or footnote-looking body text.
    epub_notes: bool,
    /// Actual emitted citations per EPUB endnote, including citations in later notes.
    epub_citation_counts: Vec<usize>,
    /// Lazy source-owned anchor allocation reserves every emitted heading
    /// and legacy note target before choosing a collision-free alternative.
    note_anchors: Option<epub_notes::Anchors>,
    /// Lazily built from source headings for noncanonical local fragments.
    link_aliases: Option<crate::anchors::HeadingAliases>,
    /// Complete HTML publications own their fragment namespace. Embedded
    /// snippets and EPUB XHTML keep the host's existing anchor contract.
    publish_heading_names: bool,
    heading_names: Option<BTreeMap<String, String>>,
    /// Pre-computed heading inventory (level, plain text, anchor id) in
    /// document order — used by the TOC marker. Ids are produced by the same
    /// fresh-state walk the heading renderer performs, so they match exactly.
    toc_entries: Vec<TocEntry>,
    /// The automatic TOC is consumed once for the whole body, including
    /// recursive containers and separately rendered diff fragments.
    automatic_toc: bool,
    /// Reused by code block highlighting to avoid one Vec allocation per fence.
    highlight_spans: Vec<Span>,
    /// Bounded per-render cache for repeated non-consecutive code blocks.
    highlight_cache: Vec<HighlightCacheEntry>,
    highlight_cache_next: usize,
    /// Bounded per-render cache for repeated formulas. Keys include source,
    /// math style and standalone-block context. Block source is exact for
    /// `data-tex`; inline source is trimmed. Only standalone blocks have a
    /// containing column in which an explicit label can be placed.
    math_cache: Vec<MathCacheEntry>,
    math_cache_next: usize,
    /// Bounded per-render cache for repeated link/image destinations.
    url_cache: Vec<UrlCacheEntry>,
    url_cache_next: usize,
    /// Raw HTML kept as sanitized markup (when passthrough is off), with
    /// the elements it left open.
    raw_html: crate::safe_html::Sanitizer,
    /// Open-element depth of the innermost container being rendered: raw
    /// closing tags may not end elements opened outside it.
    raw_html_base: usize,
}

struct HighlightCacheEntry {
    lang: String,
    code: String,
    rendered_html: String,
}

struct MathCacheEntry {
    tex: String,
    display: bool,
    standalone: bool,
    mathml: String,
}

const HIGHLIGHT_CACHE_MAX_ENTRIES: usize = 16;
// Entry counts alone do not bound memory when a fence contains megabytes of
// source. Keep useful small-block reuse without retaining enormous copies.
const HIGHLIGHT_CACHE_MAX_CODE_BYTES: usize = 16 * 1024;
const HIGHLIGHT_CACHE_MAX_LANG_BYTES: usize = 256;
const HIGHLIGHT_CACHE_MAX_HTML_BYTES: usize = 64 * 1024;
const HIGHLIGHT_SPANS_MAX_RETAINED_BYTES: usize = 256 * 1024;
const MATH_CACHE_MAX_ENTRIES: usize = 16;
const URL_CACHE_MAX_ENTRIES: usize = 32;

fn cacheable_highlight_source(lang: &str, code: &str) -> bool {
    code.len() <= HIGHLIGHT_CACHE_MAX_CODE_BYTES && lang.len() <= HIGHLIGHT_CACHE_MAX_LANG_BYTES
}

struct UrlCacheEntry {
    context: UrlContext,
    raw_url: String,
    was_safe: bool,
    /// Byte range of the trimmed destination within `raw_url` (valid iff
    /// `was_safe`), derived from the exact slice `safe_url` returned so cache
    /// hits can re-slice without repeating the trim + scheme scan.
    trim_start: usize,
    trim_end: usize,
}

impl<'a> RenderState<'a> {
    fn before_heading(&mut self, opts: &HtmlOptions, out: &mut String) {
        if std::mem::take(&mut self.automatic_toc) {
            push_toc_nav(&self.toc_entries, opts.toc_depth, out);
        }
    }

    /// Collect footnote definitions on first need. The collection is read
    /// only for ids a footnote reference mentions (the `has_def` check) or
    /// by the trailing notes section, which requires a reference — so
    /// deferring the walk to the first `Inline::FootnoteRef` is
    /// output-identical while reference-free documents skip it entirely.
    /// Runs at most once per render, over the immutable root tree.
    fn ensure_footnote_defs(&mut self) {
        if !self.footnote_defs_scanned {
            self.footnote_defs_scanned = true;
            let root = self.root_blocks;
            self.footnote_defs = collect_footnote_defs(root);
        }
    }

    fn footnote_number(&mut self, id: &str) -> Option<(usize, bool)> {
        let (number, first) = self.record_footnote_reference(id)?;
        if self.note_anchors.is_none() {
            let inventory = source_anchor_inventory(self.root_blocks.iter());
            self.note_anchors = Some(epub_notes::Anchors::new(
                &inventory.headings,
                &inventory.footnote_order,
            ));
        }
        if first && let Some(anchors) = &mut self.note_anchors {
            anchors.push(id, number);
        }
        Some((number, first))
    }

    /// Record source ownership without allocating output identifiers. The
    /// heading/note inventory uses this path, so its prepass cannot recurse
    /// into the lazy anchor allocation performed during actual rendering.
    fn record_footnote_reference(&mut self, id: &str) -> Option<(usize, bool)> {
        self.ensure_footnote_defs();
        if !self.footnote_defs.contains_key(id) {
            return None;
        }
        let next_number = self.footnote_numbers.len() + 1;
        let number = *self
            .footnote_numbers
            .entry(id.to_string())
            .or_insert(next_number);
        let first = number == next_number;
        if first {
            // Number-order record drives both trailing notes and their anchors.
            self.footnote_order.push(id.to_string());
        }
        Some((number, first))
    }

    fn push_heading_id_from_inlines(&mut self, inlines: &[Inline], out: &mut String) {
        out.push_str(self.id_prefix);
        let mut base = slug_inlines(inlines);
        if base.is_empty() {
            base.push_str("section");
        }

        let mut suffix = self
            .heading_id_suffixes
            .get(base.as_str())
            .copied()
            .unwrap_or(1);
        loop {
            if suffix == 1 {
                suffix += 1;
                if !self.heading_id_suffixes.contains_key(base.as_str()) {
                    out.push_str(&base);
                    self.heading_id_suffixes.insert(base, suffix);
                    return;
                }
                continue;
            }

            let mut candidate = String::with_capacity(base.len() + 1 + decimal_len_usize(suffix));
            candidate.push_str(&base);
            candidate.push('-');
            push_usize(&mut candidate, suffix);
            suffix += 1;
            if let Entry::Vacant(entry) = self.heading_id_suffixes.entry(candidate) {
                out.push_str(entry.key());
                entry.insert(1);
                self.heading_id_suffixes.insert(base, suffix);
                return;
            }
        }
    }

    fn open_heading(
        &mut self,
        level: u8,
        inlines: &[Inline],
        opts: &HtmlOptions,
        out: &mut String,
    ) {
        self.before_heading(opts, out);
        out.push_str("<h");
        push_u64(out, u64::from(level));
        out.push_str(" id=\"");
        let start = out.len();
        self.push_heading_id_from_inlines(inlines, out);
        let end = out.len();
        out.push_str("\">");
        // A raw author link can wrap a heading. A nested anchor would close it
        // in the browser and detach the heading text from its destination.
        if !self.publish_heading_names || self.raw_html.has_open_link() {
            return;
        }

        let canonical = &out[start..end];
        // A plain title spelling that already matches its unique ID needs no
        // inventory walk. Numbered suffixes can also be GitHub duplicate IDs
        // owned by earlier headings, even if the number here was authored.
        if self.heading_names.is_none()
            && !canonical.as_bytes().last().is_some_and(u8::is_ascii_digit)
            && let [Inline::Text(title)] = inlines
            && title
                .bytes()
                .map(|b| {
                    if b == b' ' {
                        b'-'
                    } else {
                        b.to_ascii_lowercase()
                    }
                })
                .eq(canonical.bytes())
        {
            return;
        }
        let names = self.heading_names.get_or_insert_with(|| {
            let aliases = self
                .link_aliases
                .get_or_insert_with(|| heading_identifiers_for_blocks(self.root_blocks).aliases);
            aliases
                .entries()
                .map(|(alias, target)| (target.to_owned(), alias.to_owned()))
                .collect()
        });
        if let Some(name) = names.get(canonical) {
            // HTML fragment navigation checks element IDs before named anchors.
            // The heading retains its canonical ID and its visible label.
            out.push_str("<a name=\"");
            push_escaped_attr(name, out);
            out.push_str("\" aria-hidden=\"true\"></a>");
        }
    }

    fn highlight_code(&mut self, lang: &str, code: &str, out: &mut String) {
        if let Some(entry) = self
            .highlight_cache
            .iter()
            .find(|entry| entry.lang == lang && entry.code == code)
        {
            out.push_str(&entry.rendered_html);
            return;
        }

        if !highlight_supported_into(lang, code, &mut self.highlight_spans) {
            push_escaped_text(code, out);
            return;
        }
        if !cacheable_highlight_source(lang, code) {
            emit_highlighted_spans(code, out, &self.highlight_spans);
            self.release_large_highlight_spans();
            return;
        }
        let mut rendered_html = String::with_capacity(code.len());
        emit_highlighted_spans(code, &mut rendered_html, &self.highlight_spans);
        out.push_str(&rendered_html);
        self.remember_highlight(lang, code, rendered_html);
        self.release_large_highlight_spans();
    }

    fn remember_highlight(&mut self, lang: &str, code: &str, rendered_html: String) {
        if !cacheable_highlight_source(lang, code)
            || rendered_html.capacity() > HIGHLIGHT_CACHE_MAX_HTML_BYTES
        {
            return;
        }
        let entry = HighlightCacheEntry {
            lang: lang.to_string(),
            code: code.to_string(),
            rendered_html,
        };
        if self.highlight_cache.len() < HIGHLIGHT_CACHE_MAX_ENTRIES {
            self.highlight_cache.push(entry);
            return;
        }

        self.highlight_cache[self.highlight_cache_next] = entry;
        self.highlight_cache_next = (self.highlight_cache_next + 1) % HIGHLIGHT_CACHE_MAX_ENTRIES;
    }

    fn release_large_highlight_spans(&mut self) {
        if self.highlight_spans.capacity()
            > HIGHLIGHT_SPANS_MAX_RETAINED_BYTES / std::mem::size_of::<Span>()
        {
            self.highlight_spans = Vec::new();
        }
    }

    /// Render MathML for one formula, memoized on (tex.trim(), display).
    ///
    /// Purity: `fmd_math::parse` is a pure function of its source string (the
    /// only state it touches is an idempotent empty `MacroSet` OnceLock, and
    /// `\newcommand` expansion is driven by the source itself), and
    /// `to_mathml_with_capacity` reads nothing but the parsed node, the
    /// display flag, and a buffer-capacity hint derived from the key itself
    /// (trimmed.len()) — no render options or surrounding context enter
    /// either call, and capacity never leaks into the emitted bytes. So the
    /// MathML bytes are exactly a function of (trimmed tex, display), which
    /// is the cache key. Unparseable sources return false and are NOT cached:
    /// their fallback output embeds the untrimmed tex, so it varies beyond
    /// the key (and the fallback is a cheap escape, not worth memoizing).
    /// Returns true when MathML was pushed.
    fn push_mathml_cached(&mut self, tex: &str, display: bool, out: &mut String) -> bool {
        self.push_mathml_in_context(tex, display, false, out)
    }

    fn push_mathml_in_context(
        &mut self,
        tex: &str,
        display: bool,
        standalone: bool,
        out: &mut String,
    ) -> bool {
        let trimmed = tex.trim();
        // Tagged blocks retain their complete original source in data-tex.
        // Inline entries can keep the established whitespace-normalized key.
        let key = if standalone { tex } else { trimmed };
        if let Some(entry) = self.math_cache.iter().find(|entry| {
            entry.display == display && entry.standalone == standalone && entry.tex == key
        }) {
            out.push_str(&entry.mathml);
            return true;
        }

        let mathml = if standalone {
            let Ok(formula) = fmd_math::parse_display(trimmed) else {
                return false;
            };
            let body = fmd_math::to_mathml_with_capacity(formula.body(), true, trimmed.len());
            match formula.tag_mathml() {
                Some(tag) => {
                    let multline = matches!(
                        &formula.body().kind,
                        fmd_math::NodeKind::List(items)
                            if matches!(
                                items.as_slice(),
                                [fmd_math::Node {
                                    kind: fmd_math::NodeKind::Environment { name, .. },
                                    ..
                                }] if name == "multline*"
                            )
                    );
                    tagged_equation_html(tex, &body, &tag, multline)
                }
                None => body,
            }
        } else {
            let Ok(node) = fmd_math::parse(trimmed) else {
                return false;
            };
            fmd_math::to_mathml_with_capacity(&node, display, trimmed.len())
        };
        out.push_str(&mathml);
        self.remember_math(key, display, standalone, mathml);
        true
    }

    fn remember_math(&mut self, key: &str, display: bool, standalone: bool, mathml: String) {
        let entry = MathCacheEntry {
            tex: key.to_string(),
            display,
            standalone,
            mathml,
        };
        if self.math_cache.len() < MATH_CACHE_MAX_ENTRIES {
            self.math_cache.push(entry);
            return;
        }

        self.math_cache[self.math_cache_next] = entry;
        self.math_cache_next = (self.math_cache_next + 1) % MATH_CACHE_MAX_ENTRIES;
    }

    fn push_image_source(&mut self, url: &str, opts: &HtmlOptions, out: &mut String) -> bool {
        let trimmed = url.trim_matches(|c: char| c.is_ascii_whitespace() || c.is_control());
        if data_images::is_data_uri(trimmed) {
            // An embedded payload is admitted only in image context. Keep it
            // out of the ordinary URL cache, which would retain a full copy.
            return push_html_source_data_image(trimmed, opts, out);
        }
        let Some(src) = self.safe_url_cached(url, UrlContext::Image) else {
            return false;
        };
        if opts.image_assets.is_empty() || !push_html_image_asset_data_uri(src, opts, out) {
            push_escaped_url(src, out);
        }
        true
    }

    fn canonical_local_destination(&mut self, dest: &str) -> Option<String> {
        if !dest.starts_with(['#', '?']) {
            return None;
        }
        let (_, fragment) = dest.split_once('#')?;
        if !(fragment.starts_with('-')
            || fragment.ends_with('-')
            || fragment.contains("--")
            || fragment.contains(['_', '%'])
            || fragment.as_bytes().last().is_some_and(u8::is_ascii_digit))
        {
            return None;
        }
        let roots = self.root_blocks;
        self.link_aliases
            .get_or_insert_with(|| heading_identifiers_for_blocks(roots).aliases)
            .destination(dest)
    }

    fn safe_url_cached<'u>(&mut self, url: &'u str, context: UrlContext) -> Option<&'u str> {
        if let Some(entry) = self
            .url_cache
            .iter()
            .find(|entry| entry.context == context && entry.raw_url == url)
        {
            return if entry.was_safe {
                // `raw_url == url` byte-for-byte, so the cached range of the
                // trimmed slice safe_url computed at miss time re-slices to the
                // identical subslice of this url.
                url.get(entry.trim_start..entry.trim_end)
            } else {
                None
            };
        }

        let safe = safe_url(url, context);
        let (trim_start, trim_end) = match safe {
            Some(trimmed) => {
                let start = trimmed.as_ptr() as usize - url.as_ptr() as usize;
                (start, start + trimmed.len())
            }
            None => (0, 0),
        };
        let entry = UrlCacheEntry {
            context,
            raw_url: url.to_string(),
            was_safe: safe.is_some(),
            trim_start,
            trim_end,
        };
        if self.url_cache.len() < URL_CACHE_MAX_ENTRIES {
            self.url_cache.push(entry);
        } else {
            self.url_cache[self.url_cache_next] = entry;
            self.url_cache_next = (self.url_cache_next + 1) % URL_CACHE_MAX_ENTRIES;
        }
        safe
    }
}

fn diagram_fallback_notice(error: crate::diagrams::DiagramError, out: &mut String) {
    out.push_str("<p class=\"fmd-diagram-fallback\" data-fmd-diagram-error=\"");
    out.push_str(error.code());
    out.push_str("\">Diagram retained as source: ");
    push_escaped_text(error.message, out);
    out.push_str(".</p>\n");
}

fn render_blocks<'a, 'b>(
    blocks: &'b [Block],
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'a>,
) {
    let saved_base = state.raw_html_base;
    state.raw_html_base = state.raw_html.depth();
    for block in blocks {
        render_block(block, out, opts, state);
    }
    // Raw HTML may span blocks of one container (a centered `<div>` around
    // Markdown), but never escapes it.
    let base = state.raw_html_base;
    state.raw_html.close_to(base, out);
    state.raw_html_base = saved_base;
}

/// Escape text, replacing GitHub emoji shortcodes (`:rocket:`) with their
/// Unicode emoji. Only prose text is scanned: code spans, URLs and raw HTML
/// never reach here, and unknown `:names:` stay literal.
fn push_text_with_shortcodes(text: &str, out: &mut String) {
    if !text.contains(':') {
        push_escaped_text(text, out);
        return;
    }
    let bytes = text.as_bytes();
    let mut written = 0usize;
    let mut i = 0usize;
    while let Some(offset) = text[i..].find(':') {
        let open = i + offset;
        let name_start = open + 1;
        let name_len = bytes[name_start..]
            .iter()
            .take(41)
            .take_while(|&&b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'+' | b'-')
            })
            .count();
        let close = name_start + name_len;
        if name_len > 0
            && name_len <= 40
            && bytes.get(close) == Some(&b':')
            && let Some(emoji) = crate::emoji_shortcodes::lookup(&text[name_start..close])
        {
            push_escaped_text(&text[written..open], out);
            out.push_str(emoji);
            written = close + 1;
            i = close + 1;
            continue;
        }
        i = name_start;
    }
    push_escaped_text(&text[written..], out);
}

/// Write sanitized raw HTML: allowlisted markup with vetted URLs (local
/// images embedded like Markdown images), everything else escaped.
fn push_sanitized_html(
    raw: &str,
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'_>,
) {
    let mut sanitizer = std::mem::take(&mut state.raw_html);
    let base = state.raw_html_base;
    sanitizer.feed_with_link_context(
        raw,
        base,
        state.in_link,
        out,
        &mut |url, kind, out| match kind {
            crate::safe_html::UrlKind::Link => {
                let replacement = state.canonical_local_destination(url);
                let url = replacement.as_deref().unwrap_or(url);
                let prefix = state.id_prefix;
                match state.safe_url_cached(url, UrlContext::Link) {
                    Some(href) => {
                        push_link_href(href, prefix, out);
                        true
                    }
                    None => false,
                }
            }
            crate::safe_html::UrlKind::Image => state.push_image_source(url, opts, out),
        },
    );
    state.raw_html = sanitizer;
}

fn initial_body_capacity(blocks: usize) -> usize {
    blocks.saturating_mul(4096).min(4 * 1024 * 1024)
}

fn render_block<'a, 'b>(
    block: &'b Block,
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'a>,
) {
    match block {
        Block::FootnoteDefinition { .. } => {}
        Block::PageBreak => {
            out.push_str("<div class=\"fmd-pagebreak\" style=\"break-after: page;\"></div>\n");
        }
        Block::Heading { level, inlines } => {
            state.open_heading(*level, inlines, opts, out);
            render_inlines(inlines, out, opts, state);
            out.push_str("</h");
            push_u64(out, u64::from(*level));
            out.push_str(">\n");
        }
        Block::Paragraph(inlines) => {
            if let Some(max_depth) = toc_marker_depth(inlines) {
                // TOC marker: replace the paragraph with the generated nav.
                push_toc_nav(&state.toc_entries, max_depth.or(opts.toc_depth), out);
                return;
            }
            out.push_str("<p>");
            render_inlines(inlines, out, opts, state);
            out.push_str("</p>\n");
        }
        Block::CodeBlock { lang, code } => {
            let l_str = lang.as_deref().unwrap_or("");
            if crate::diagrams::is_diagram_code(code, l_str) {
                match crate::diagrams::render_diagram_checked(code, l_str) {
                    Ok(diagram) => {
                        if state.retain_diagrams {
                            state.diagrams.capture(
                                l_str,
                                code,
                                &diagram.svg,
                                diagram.alternative_text,
                            );
                        }
                        out.push_str("<div class=\"fmd-diagram-wrapper\">\n");
                        out.push_str(&diagram.svg);
                        out.push_str("</div>\n");
                        return;
                    }
                    Err(error) => diagram_fallback_notice(error, out),
                }
            }

            out.push_str("<pre><code");
            if let Some(l) = lang.as_deref() {
                out.push_str(" class=\"language-");
                push_escaped_attr(l, out);
                out.push('"');
            }
            out.push('>');
            // Supported languages use the shared highlighter; unknown languages
            // remain plain escaped code inside the language-tagged block.
            match lang.as_deref() {
                Some(l) => state.highlight_code(l, code, out),
                None => push_escaped_text(code, out),
            }
            out.push_str("</code></pre>\n");
        }
        Block::BlockQuote(inner) => match alert_body(inner) {
            Some((tag, label, body)) => {
                // GitHub alert: the [!TAG] marker line becomes the callout
                // title; the remaining blocks render as the body. The tag
                // line itself is consumed (GFM puts it alone on its line).
                out.push_str("<aside class=\"callout callout-");
                out.push_str(tag);
                out.push_str("\">\n<p class=\"callout-title\">");
                out.push_str(label);
                out.push_str("</p>\n");
                render_blocks(&body, out, opts, state);
                out.push_str("</aside>\n");
            }
            None => {
                out.push_str("<blockquote>\n");
                render_blocks(inner, out, opts, state);
                out.push_str("</blockquote>\n");
            }
        },
        Block::List(list) => render_list(list, out, opts, state),
        Block::DefinitionList(items) => render_definition_list(items, out, opts, state),
        Block::Table(table) => render_table(table, out, opts, state),
        Block::ThematicBreak => out.push_str("<hr>\n"),
        Block::MathBlock(tex) => {
            if state.push_mathml_in_context(tex, true, true, out) {
                out.push('\n');
            } else {
                out.push_str("<div class=\"math display\">\\[");
                push_escaped_text(tex, out);
                out.push_str("\\]</div>\n");
            }
        }
        Block::HtmlBlock(html) => {
            if opts.allow_raw_html {
                out.push_str(html);
                out.push('\n');
            } else if crate::safe_html::Sanitizer::keeps_markup(html) {
                push_sanitized_html(html, out, opts, state);
                out.push('\n');
            } else {
                // Only comments, text or tags outside the safe subset: keep
                // the visible source as a paragraph, as before.
                let mut body = String::new();
                push_sanitized_html(html, &mut body, opts, state);
                if !body.trim().is_empty() {
                    out.push_str("<p>");
                    out.push_str(body.trim());
                    out.push_str("</p>\n");
                }
            }
        }
    }
}

/// The browser owns the column width, so body and label occupy separate grid
/// cells. Equal outside tracks keep a fitting equation centered; an oversized
/// pair scrolls as a complete unit instead of clipping or overlapping its tag.
/// Layout styles belong only to this new wrapper, preserving ordinary output
/// bytes and keeping labels usable with a caller-supplied replacement sheet.
fn tagged_equation_html(source: &str, body: &str, tag: &str, multline: bool) -> String {
    let mut out = String::new();
    out.push_str("<div class=\"fmd-tagged-equation\" style=\"overflow-x:auto\" data-tex=\"");
    push_escaped_attr(source, &mut out);
    if multline {
        // A multline uses all space between equal label gutters. The hidden
        // mirror measures arbitrary styled MathML without script or fixed
        // guesses, and is excluded from both painting and accessibility.
        out.push_str("\"><div class=\"fmd-equation-row\" style=\"display:grid;grid-template-columns:max-content minmax(max-content,1fr) max-content;column-gap:1em;align-items:center;min-width:max-content\"><div class=\"fmd-equation-gutter\" aria-hidden=\"true\" style=\"grid-column:1;visibility:hidden\">");
        out.push_str(tag);
        out.push_str("</div><div class=\"fmd-equation-body\" style=\"grid-column:2\">");
    } else {
        out.push_str("\"><div class=\"fmd-equation-row\" style=\"display:grid;grid-template-columns:1fr max-content 1fr;column-gap:1em;align-items:center;min-width:max-content\"><div class=\"fmd-equation-body\" style=\"grid-column:2\">");
    }
    out.push_str(body);
    out.push_str("</div><div class=\"fmd-equation-tag\" style=\"grid-column:3;justify-self:end\">");
    out.push_str(tag);
    out.push_str("</div></div></div>");
    out
}

fn render_definition_list<'a, 'b>(
    items: &'b [crate::ast::DefinitionItem],
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'a>,
) {
    out.push_str("<dl>\n");
    for item in items {
        for term in &item.terms {
            out.push_str("<dt>");
            render_inlines(term, out, opts, state);
            out.push_str("</dt>\n");
        }
        for def in &item.definitions {
            out.push_str("<dd>");
            render_inlines(def, out, opts, state);
            out.push_str("</dd>\n");
        }
    }
    out.push_str("</dl>\n");
}

fn render_list<'a, 'b>(
    list: &'b List,
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'a>,
) {
    let tag = if list.ordered { "ol" } else { "ul" };
    if list.ordered && list.start != 1 {
        out.push('<');
        out.push_str(tag);
        out.push_str(" start=\"");
        push_u64(out, list.start);
        out.push_str("\">\n");
    } else {
        out.push('<');
        out.push_str(tag);
        out.push_str(">\n");
    }
    for item in &list.items {
        match item.task {
            Some(checked) => {
                out.push_str("<li class=\"task\"><input type=\"checkbox\" disabled");
                if checked {
                    out.push_str(" checked");
                }
                out.push_str("> ");
            }
            None => {
                let starts_with_tight_paragraph = item.blocks.is_empty()
                    || (list.tight && matches!(item.blocks.first(), Some(Block::Paragraph(_))));
                if starts_with_tight_paragraph {
                    out.push_str("<li>");
                } else {
                    out.push_str("<li>\n");
                }
            }
        }
        // Tight lists strip the <p> wrapper from every direct-child paragraph of
        // an item (CommonMark tight-list rendering) — including items that also
        // hold a nested list or other block. Loose lists and non-paragraph blocks
        // render normally. A stripped paragraph followed by another block is
        // separated by a newline so the following block opens on its own line.
        for (idx, block) in item.blocks.iter().enumerate() {
            match block {
                Block::Paragraph(inlines) if list.tight && toc_marker_depth(inlines).is_none() => {
                    render_inlines(inlines, out, opts, state);
                    if idx + 1 < item.blocks.len() {
                        out.push('\n');
                    }
                }
                _ => render_block(block, out, opts, state),
            }
        }
        out.push_str("</li>\n");
    }
    out.push_str("</");
    out.push_str(tag);
    out.push_str(">\n");
}

fn render_table<'a, 'b>(
    table: &'b crate::ast::Table,
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'a>,
) {
    if let Some(rows) = crate::table_format::financial_rows(table) {
        financial_tables::render(table, &rows, out, opts, state);
        return;
    }
    out.push_str(
        "<div class=\"table-wrap\" role=\"region\" aria-label=\"Markdown table\" tabindex=\"0\">\n",
    );
    let spans = table.spans().unwrap_or_default();
    // The AST has one semantic header row. A cell spanning that boundary must
    // remain in one HTML row group; splitting it across thead/tbody would make
    // the browser truncate its vertical extent and shift later cells.
    let header_crosses = spans.rows.first().is_some_and(|span| span.row == 0);
    out.push_str(if header_crosses {
        "<table>\n<tbody>\n<tr>"
    } else {
        "<table>\n<thead>\n<tr>"
    });
    let mut cursor = spans.cursor();
    cursor.advance_to(0);
    render_table_cells(&table.head, &table.align, &cursor, true, out, opts, state);
    out.push_str(if header_crosses {
        "</tr>\n"
    } else {
        "</tr>\n</thead>\n<tbody>\n"
    });
    for (index, row) in table.rows.iter().enumerate() {
        cursor.advance_to(index + 1);
        out.push_str("<tr>");
        render_table_cells(row, &table.align, &cursor, false, out, opts, state);
        out.push_str("</tr>\n");
    }
    out.push_str("</tbody>\n</table>\n");
    out.push_str("</div>\n");
}

fn render_table_cells(
    cells: &[Vec<Inline>],
    align: &[Align],
    spans: &TableSpanCursor<'_>,
    header: bool,
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'_>,
) {
    for (column, cell) in cells.iter().enumerate() {
        let span = spans.cell(column);
        if span.row != spans.row() || span.column != column {
            continue;
        }
        out.push_str(if header { "<th" } else { "<td" });
        if span.column_span > 1 {
            out.push_str(" colspan=\"");
            push_u64(out, span.column_span as u64);
            out.push('"');
            if header {
                out.push_str(" scope=\"colgroup\"");
            }
        }
        if span.row_span > 1 {
            out.push_str(" rowspan=\"");
            push_u64(out, span.row_span as u64);
            out.push('"');
        }
        out.push_str(align_attr(
            align.get(column).copied().unwrap_or(Align::None),
        ));
        out.push('>');
        render_inlines(cell, out, opts, state);
        out.push_str(if header { "</th>" } else { "</td>" });
    }
}

fn align_attr(a: Align) -> &'static str {
    match a {
        Align::Left => " style=\"text-align:left\"",
        Align::Center => " style=\"text-align:center\"",
        Align::Right | Align::Decimal => " style=\"text-align:right\"",
        Align::None => "",
    }
}

fn render_inlines(
    inlines: &[Inline],
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'_>,
) {
    let saved_base = state.raw_html_base;
    state.raw_html_base = state.raw_html.depth();
    render_inlines_body(inlines, out, opts, state);
    // Inline raw HTML closes with its inline run.
    let base = state.raw_html_base;
    state.raw_html.close_to(base, out);
    state.raw_html_base = saved_base;
}

/// Markdown links and sanitized raw anchors share revision-local fragments.
/// The ordinary empty prefix retains the exact standalone URL serialization.
fn push_link_href(href: &str, prefix: &str, out: &mut String) {
    if let Some(anchor) = href.strip_prefix('#').filter(|s| !s.is_empty()) {
        out.push('#');
        push_escaped_attr(prefix, out);
        push_escaped_url(anchor, out);
    } else {
        push_escaped_url(href, out);
    }
}

fn render_link_open(
    dest: &str,
    title: Option<&str>,
    out: &mut String,
    state: &mut RenderState<'_>,
) -> bool {
    if state.in_link || state.raw_html.has_open_link() {
        return false;
    }
    let replacement = state.canonical_local_destination(dest);
    let dest = replacement.as_deref().unwrap_or(dest);
    let prefix = state.id_prefix;
    let Some(href) = state.safe_url_cached(dest, UrlContext::Link) else {
        return false;
    };
    out.push_str("<a href=\"");
    push_link_href(href, prefix, out);
    out.push('"');
    if let Some(title) = title {
        out.push_str(" title=\"");
        push_escaped_attr(title, out);
        out.push('"');
    }
    out.push('>');
    state.in_link = true;
    true
}

fn render_inlines_body(
    inlines: &[Inline],
    out: &mut String,
    opts: &HtmlOptions,
    state: &mut RenderState<'_>,
) {
    for inl in inlines {
        match inl {
            Inline::Text(t) => push_text_with_shortcodes(t, out),
            Inline::FootnoteRef { id } => {
                render_footnote_ref(id, out, state);
            }
            Inline::Emphasis(c) => {
                out.push_str("<em>");
                render_inlines(c, out, opts, state);
                out.push_str("</em>");
            }
            Inline::Strong(c) => {
                out.push_str("<strong>");
                render_inlines(c, out, opts, state);
                out.push_str("</strong>");
            }
            Inline::Strikethrough(c) => {
                out.push_str("<del>");
                render_inlines(c, out, opts, state);
                out.push_str("</del>");
            }
            Inline::Code(t) => {
                out.push_str("<code>");
                push_escaped_text(t, out);
                out.push_str("</code>");
            }
            Inline::Link {
                dest,
                title,
                content,
            } => {
                let linked = render_link_open(dest, title.as_deref(), out, state);
                render_inlines(content, out, opts, state);
                if linked {
                    out.push_str("</a>");
                    state.in_link = false;
                }
            }
            Inline::Image { dest, title, alt } => {
                let start = out.len();
                out.push_str("<img src=\"");
                if state.push_image_source(dest, opts, out) {
                    out.push_str("\" alt=\"");
                    push_escaped_attr(alt, out);
                    out.push('"');
                    if let Some(title) = title.as_deref() {
                        out.push_str(" title=\"");
                        push_escaped_attr(title, out);
                        out.push('"');
                    }
                    out.push('>');
                } else {
                    out.truncate(start);
                    push_escaped_text(alt, out);
                }
            }
            Inline::SoftBreak => out.push('\n'),
            Inline::HardBreak => out.push_str("<br>\n"),
            Inline::Html(h) => {
                if opts.allow_raw_html {
                    out.push_str(h);
                } else {
                    push_sanitized_html(h, out, opts, state);
                }
            }
            Inline::Math(tex) => {
                if !state.push_mathml_cached(tex, false, out) {
                    out.push_str("<span class=\"math inline\">\\(");
                    push_escaped_text(tex, out);
                    out.push_str("\\)</span>");
                }
            }
            Inline::DisplayMath(tex) => {
                if !state.push_mathml_cached(tex, true, out) {
                    out.push_str("<span class=\"math display\">\\[");
                    push_escaped_text(tex, out);
                    out.push_str("\\]</span>");
                }
            }
        }
    }
}

/// Use the same image-only admission for rendering and saved workspace bindings.
/// A rejected explicit data-image override must remain rejected after editing.
pub(crate) fn push_html_source_data_image(
    dest: &str,
    opts: &HtmlOptions,
    out: &mut String,
) -> bool {
    let dest = dest.trim_matches(|c: char| c.is_ascii_whitespace() || c.is_control());
    data_images::is_data_uri(dest) && data_images::push(dest, opts, out)
}

pub(crate) fn push_html_image_asset_data_uri(
    dest: &str,
    opts: &HtmlOptions,
    out: &mut String,
) -> bool {
    let Some((mime, bytes)) = html_image_asset(dest, opts) else {
        return false;
    };
    push_html_image_data_uri(mime, bytes, out);
    true
}

fn push_html_image_data_uri(mime: &str, bytes: &[u8], out: &mut String) {
    let bytes = if mime == "image/svg+xml" {
        svg_without_remote_style_imports(bytes)
    } else {
        Cow::Borrowed(bytes)
    };
    out.push_str("data:");
    out.push_str(mime);
    out.push_str(";base64,");
    push_base64_encoded(out, bytes.as_ref());
}

fn html_image_asset<'a>(dest: &str, opts: &'a HtmlOptions) -> Option<(&'static str, &'a [u8])> {
    let dest = dest.trim();
    // Select the binding before validating its bytes, as PDF, SVG and source
    // data images do. A rejected override must not expose a later duplicate.
    let asset = opts
        .image_assets
        .iter()
        .find(|asset| asset.destination.trim() == dest)?;
    html_image_asset_mime(&asset.bytes).map(|mime| (mime, asset.bytes.as_slice()))
}

/// Asset keys are URLs or opaque host identifiers, not MIME declarations.
/// Infer only the supported image formats from their bytes; unsupported
/// payloads retain the ordinary safe-URL fallback instead of gaining a MIME
/// type merely because a caller supplied a misleading filename.
fn html_image_asset_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if looks_like_svg(bytes) {
        return Some("image/svg+xml");
    }
    None
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        let skip = if rest.starts_with("<?") {
            rest.find("?>").map(|end| end + 2)
        } else if rest.starts_with("<!--") {
            rest.find("-->").map(|end| end + 3)
        } else if starts_with_ascii_case_insensitive(rest, "<!DOCTYPE") {
            // Ignore quoted '>' and internal-subset declarations while
            // locating the end of an SVG exporter's optional XML doctype.
            let mut quote = None;
            let mut brackets = 0usize;
            rest.bytes().enumerate().find_map(|(index, byte)| {
                if let Some(delimiter) = quote {
                    if byte == delimiter {
                        quote = None;
                    }
                } else {
                    match byte {
                        b'\'' | b'"' => quote = Some(byte),
                        b'[' => brackets += 1,
                        b']' => brackets = brackets.saturating_sub(1),
                        b'>' if brackets == 0 => return Some(index + 1),
                        _ => {}
                    }
                }
                None
            })
        } else {
            // A mention inside arbitrary XML/HTML, or a tag such as
            // <svgscript>, is not evidence of an SVG document root.
            return starts_with_ascii_case_insensitive(rest, "<svg")
                && rest
                    .as_bytes()
                    .get(4)
                    .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'));
        };
        let Some(skip) = skip else {
            return false;
        };
        rest = rest[skip..].trim_start();
    }
}

fn svg_without_remote_style_imports(bytes: &[u8]) -> Cow<'_, [u8]> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Cow::Borrowed(bytes);
    };
    if !contains_ascii_case_insensitive(text, "@import") {
        return Cow::Borrowed(bytes);
    }

    let mut out = String::with_capacity(text.len());
    let mut search = 0;
    let mut last = 0;
    let mut changed = false;
    while let Some(style_rel) = find_ascii_case_insensitive(&text[search..], "<style") {
        let style_start = search + style_rel;
        let Some(open_end_rel) = text[style_start..].find('>') else {
            break;
        };
        let content_start = style_start + open_end_rel + 1;
        let Some(close_rel) = find_ascii_case_insensitive(&text[content_start..], "</style") else {
            break;
        };
        let content_end = content_start + close_rel;
        if let Some(cleaned) = css_without_remote_imports(&text[content_start..content_end]) {
            out.push_str(&text[last..content_start]);
            out.push_str(&cleaned);
            last = content_end;
            changed = true;
        }
        search = content_end;
    }

    if changed {
        out.push_str(&text[last..]);
        Cow::Owned(out.into_bytes())
    } else {
        Cow::Borrowed(bytes)
    }
}

fn css_without_remote_imports(css: &str) -> Option<String> {
    let mut out = String::with_capacity(css.len());
    let mut search = 0;
    let mut last = 0;
    let mut changed = false;
    while let Some(import_rel) = find_ascii_case_insensitive(&css[search..], "@import") {
        let import_start = search + import_rel;
        let Some(statement_end) = css_import_statement_end(css, import_start) else {
            break;
        };
        let statement = &css[import_start..statement_end];
        if css_import_at_rule_boundary(css, import_start)
            && css_import_statement_is_remote(statement)
        {
            out.push_str(&css[last..import_start]);
            let mut next = statement_end;
            while css
                .as_bytes()
                .get(next)
                .is_some_and(u8::is_ascii_whitespace)
            {
                next += 1;
            }
            last = next;
            search = next;
            changed = true;
        } else {
            search = statement_end;
        }
    }

    if changed {
        out.push_str(&css[last..]);
        Some(out)
    } else {
        None
    }
}

fn css_import_statement_is_remote(statement: &str) -> bool {
    contains_ascii_case_insensitive(statement, "http://")
        || contains_ascii_case_insensitive(statement, "https://")
        || css_import_url_value(statement).is_some_and(|url| url.starts_with("//"))
}

fn css_import_url_value(statement: &str) -> Option<&str> {
    let mut value = statement.trim_start();
    if !starts_with_ascii_case_insensitive(value, "@import") {
        return None;
    }
    value = trim_css_ws_and_comments_start(&value["@import".len()..]);
    if starts_with_ascii_case_insensitive(value, "url") {
        let mut args = trim_css_ws_and_comments_start(&value[3..]);
        args = args.strip_prefix('(')?;
        let end = args.rfind(')')?;
        return Some(unquote_css_url(args[..end].trim()));
    }
    let quote = value.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') {
        return None;
    }
    let mut idx = 1usize;
    while idx < value.len() {
        let byte = value.as_bytes()[idx];
        if byte == b'\\' {
            idx = (idx + 2).min(value.len());
            continue;
        }
        if byte == quote {
            return value.get(1..idx);
        }
        idx += 1;
    }
    None
}

fn trim_css_ws_and_comments_start(mut value: &str) -> &str {
    loop {
        value = value.trim_start();
        let Some(rest) = value.strip_prefix("/*") else {
            return value;
        };
        let Some(end) = rest.find("*/") else {
            return value;
        };
        value = &rest[end + 2..];
    }
}

fn unquote_css_url(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && matches!(bytes.first(), Some(b'\'' | b'"'))
        && bytes.last() == bytes.first()
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn css_import_statement_end(css: &str, import_start: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut idx = import_start;
    let mut quote = None;
    let mut paren_depth = 0usize;
    let mut in_comment = false;

    while idx < bytes.len() {
        let byte = bytes[idx];
        if in_comment {
            if byte == b'*' && bytes.get(idx + 1) == Some(&b'/') {
                idx += 2;
                in_comment = false;
            } else {
                idx += 1;
            }
            continue;
        }

        if let Some(quote_byte) = quote {
            if byte == b'\\' {
                idx += 1;
                if idx < bytes.len() {
                    idx += 1;
                }
                continue;
            }
            if byte == quote_byte {
                quote = None;
            }
            idx += 1;
            continue;
        }

        if byte == b'/' && bytes.get(idx + 1) == Some(&b'*') {
            idx += 2;
            in_comment = true;
            continue;
        }

        match byte {
            b'\'' | b'"' => {
                quote = Some(byte);
                idx += 1;
            }
            b'(' => {
                paren_depth += 1;
                idx += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                idx += 1;
            }
            b';' if paren_depth == 0 => return Some(idx + 1),
            _ => idx += 1,
        }
    }

    (quote.is_none() && paren_depth == 0).then_some(bytes.len())
}

fn css_import_at_rule_boundary(css: &str, import_start: usize) -> bool {
    let bytes = css.as_bytes();
    let mut idx = import_start;
    loop {
        while idx > 0 && bytes[idx - 1].is_ascii_whitespace() {
            idx -= 1;
        }
        if idx >= 2
            && bytes[idx - 2] == b'*'
            && bytes[idx - 1] == b'/'
            && let Some(comment_start) = css[..idx - 2].rfind("/*")
        {
            idx = comment_start;
            continue;
        }
        break;
    }
    idx == 0 || matches!(bytes[idx - 1], b';' | b'}')
}

#[inline(always)]
fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    find_ascii_case_insensitive(haystack, needle).is_some()
}

#[inline(always)]
fn starts_with_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

#[inline(always)]
fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

#[inline(always)]
fn push_u64(out: &mut String, value: u64) {
    if value < 10 {
        out.push((b'0' + value as u8) as char);
        return;
    }
    let mut buf = [0u8; 20];
    let mut n = value;
    let mut idx = buf.len();
    loop {
        idx -= 1;
        buf[idx] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[idx..]).unwrap_or("0"));
}

#[inline(always)]
fn push_usize(out: &mut String, value: usize) {
    if value < 10 {
        out.push((b'0' + value as u8) as char);
        return;
    }
    let mut buf = [0u8; 20];
    let mut n = value;
    let mut idx = buf.len();
    loop {
        idx -= 1;
        buf[idx] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[idx..]).unwrap_or("0"));
}

fn decimal_len_usize(mut value: usize) -> usize {
    let mut len = 1;
    while value >= 10 {
        value /= 10;
        len += 1;
    }
    len
}

pub(crate) fn inlines_to_plain(inlines: &[Inline]) -> String {
    let mut s = String::new();
    push_inlines_to_plain(inlines, &mut s);
    s
}

pub(crate) fn push_inlines_to_plain(inlines: &[Inline], out: &mut String) {
    for inl in inlines {
        match inl {
            Inline::Text(t) | Inline::Code(t) | Inline::Math(t) | Inline::DisplayMath(t) => {
                out.push_str(t)
            }
            Inline::FootnoteRef { id } => {
                out.push_str("[^");
                out.push_str(id);
                out.push(']');
            }
            Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strikethrough(c) => {
                push_inlines_to_plain(c, out);
            }
            Inline::Link { content, .. } => push_inlines_to_plain(content, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
            Inline::Html(html) => out.push_str(&crate::safe_html::visible_text(html)),
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn slug(text: &str) -> String {
    crate::anchors::text_slug(text)
}

pub(crate) fn slug_inlines(inlines: &[Inline]) -> String {
    crate::anchors::heading_slug(inlines)
}

/// Walk blocks in document order collecting headings (container-aware,
/// mirroring the block renderer's recursion) and compute each heading's
/// anchor id with a fresh collision-suffix state — the exact walk the
/// heading renderer performs, so ids match render-time assignment.
pub(crate) fn collect_toc_entries(blocks: &[Block]) -> Vec<TocEntry> {
    // Uses a throwaway RenderState so the TOC's anchor ids are produced by
    // the SAME assignment code the heading renderer runs — identical ids by
    // construction, no mirror to drift.
    let mut state = RenderState::default();
    let mut entries = Vec::new();
    walk_anchor_blocks(blocks, false, &mut |block| {
        if let Block::Heading { level, inlines } = block {
            let mut plain = String::new();
            push_inlines_to_plain(inlines, &mut plain);
            let mut id = String::new();
            state.push_heading_id_from_inlines(inlines, &mut id);
            entries.push(TocEntry {
                level: *level,
                text: plain,
                id,
            });
        }
    });
    entries
}

/// Source-order heading slots, including omitted note definitions. IDs come
/// from the renderer's allocator in actual body/first-reference note order.
/// Export transformations can therefore retain identity without matching text
/// or accidentally treating a colliding footnote anchor as a heading.
pub(crate) struct HeadingIdentifiers {
    pub(crate) headings: Vec<Option<String>>,
    pub(crate) other_anchors: BTreeSet<String>,
    /// Actual note destinations, in first-reference order. Source identities
    /// stay separate from allocated IDs so book links can address the same
    /// note even when a heading owns its traditional fragment spelling.
    pub(crate) footnotes: Vec<FootnoteIdentifiers>,
    pub(crate) aliases: crate::anchors::HeadingAliases,
}

pub(crate) struct FootnoteIdentifiers {
    pub(crate) source_id: String,
    pub(crate) body: String,
    pub(crate) reference: String,
}

struct SourceAnchorInventory {
    headings: Vec<Option<String>>,
    footnote_order: Vec<String>,
    aliases: crate::anchors::HeadingAliases,
}

pub(crate) fn heading_identifiers(doc: &Document) -> HeadingIdentifiers {
    heading_identifiers_for_blocks(&doc.blocks)
}

fn heading_identifiers_for_blocks(blocks: &[Block]) -> HeadingIdentifiers {
    heading_identifiers_for_roots(blocks.iter())
}

/// Preserve publication identity for borrowed spanned roots without cloning
/// their AST. The slots still include nested and omitted note headings, in
/// source order, while allocation follows actual body/first-reference order.
pub(crate) fn spanned_heading_identifiers(doc: &crate::SpannedDocument) -> HeadingIdentifiers {
    heading_identifiers_for_roots(doc.iter_blocks().map(|block| &block.node))
}

fn heading_identifiers_for_roots<'a>(
    roots: impl Iterator<Item = &'a Block> + Clone,
) -> HeadingIdentifiers {
    let inventory = source_anchor_inventory(roots);
    let mut anchors = epub_notes::Anchors::new(&inventory.headings, &inventory.footnote_order);
    for (index, id) in inventory.footnote_order.iter().enumerate() {
        anchors.push(id, index + 1);
    }
    let footnotes: Vec<_> = inventory
        .footnote_order
        .into_iter()
        .zip(anchors.into_pairs())
        .map(|(source_id, (body, reference))| FootnoteIdentifiers {
            source_id,
            body,
            reference,
        })
        .collect();
    let other_anchors: BTreeSet<String> = footnotes
        .iter()
        .flat_map(|note| [note.body.clone(), note.reference.clone()])
        .collect();
    let mut aliases = inventory.aliases;
    for id in &other_anchors {
        aliases.reserve(id);
    }
    HeadingIdentifiers {
        headings: inventory.headings,
        other_anchors,
        footnotes,
        aliases,
    }
}

fn source_anchor_inventory<'a>(
    roots: impl Iterator<Item = &'a Block> + Clone,
) -> SourceAnchorInventory {
    let mut ordinals = HashMap::new();
    let mut definitions = BTreeMap::new();
    for root in roots.clone() {
        walk_anchor_blocks(std::slice::from_ref(root), true, &mut |block| {
            match block {
                Block::Heading { .. } => {
                    let ordinal = ordinals.len();
                    // Pointers identify nodes in this immutable tree only. They
                    // never enter serialized data or determine emission order.
                    ordinals.insert(std::ptr::from_ref(block), ordinal);
                }
                Block::FootnoteDefinition { id, blocks } => {
                    definitions.entry(id.as_str()).or_insert(blocks.as_slice());
                }
                _ => {}
            }
        });
    }
    let mut headings = vec![None; ordinals.len()];
    let mut aliases = crate::anchors::HeadingAliases::default();
    let mut state = RenderState {
        // The source-order walk already visits every definition, including
        // those nested in duplicate bodies. Reuse that borrowed inventory.
        footnote_defs: definitions,
        footnote_defs_scanned: true,
        ..RenderState::default()
    };
    for root in roots {
        collect_emitted_heading_ids(
            std::slice::from_ref(root),
            &ordinals,
            &mut headings,
            &mut state,
            &mut aliases,
        );
    }
    let mut cursor = 0;
    while let Some(id) = state.footnote_order.get(cursor) {
        let blocks = state.footnote_defs.get(id.as_str()).copied();
        cursor += 1;
        if let Some(blocks) = blocks {
            collect_emitted_heading_ids(blocks, &ordinals, &mut headings, &mut state, &mut aliases);
        }
    }
    SourceAnchorInventory {
        headings,
        footnote_order: state.footnote_order,
        aliases,
    }
}

fn walk_anchor_blocks<'a>(
    blocks: &'a [Block],
    definitions: bool,
    visit: &mut impl FnMut(&'a Block),
) {
    for block in blocks {
        visit(block);
        match block {
            Block::BlockQuote(inner) => walk_anchor_blocks(inner, definitions, visit),
            Block::List(list) => {
                for item in &list.items {
                    walk_anchor_blocks(&item.blocks, definitions, visit);
                }
            }
            Block::FootnoteDefinition { blocks, .. } if definitions => {
                walk_anchor_blocks(blocks, definitions, visit);
            }
            _ => {}
        }
    }
}

fn collect_emitted_heading_ids<'a>(
    blocks: &'a [Block],
    ordinals: &HashMap<*const Block, usize>,
    headings: &mut [Option<String>],
    state: &mut RenderState<'a>,
    aliases: &mut crate::anchors::HeadingAliases,
) {
    fn references(inlines: &[Inline], state: &mut RenderState<'_>) {
        for inline in inlines {
            match inline {
                Inline::FootnoteRef { id } => {
                    let _ = state.record_footnote_reference(id);
                }
                Inline::Emphasis(inner)
                | Inline::Strong(inner)
                | Inline::Strikethrough(inner)
                | Inline::Link { content: inner, .. } => references(inner, state),
                _ => {}
            }
        }
    }
    walk_anchor_blocks(blocks, false, &mut |block| match block {
        Block::Heading { inlines, .. } => {
            let mut id = String::new();
            state.push_heading_id_from_inlines(inlines, &mut id);
            aliases.heading(inlines, &id);
            // Every visited heading was indexed by the all-definition walk.
            headings[ordinals[&std::ptr::from_ref(block)]] = Some(id);
            references(inlines, state);
        }
        Block::Paragraph(inlines) => references(inlines, state),
        Block::Table(table) => {
            for cell in table.head.iter().chain(table.rows.iter().flatten()) {
                references(cell, state);
            }
        }
        Block::DefinitionList(items) => {
            for item in items {
                for inlines in item.terms.iter().chain(&item.definitions) {
                    references(inlines, state);
                }
            }
        }
        _ => {}
    });
}

/// Nested-list TOC emission from pre-computed entries.
fn push_toc_nav(entries: &[TocEntry], max_depth: Option<u8>, out: &mut String) {
    let filtered: Vec<&TocEntry> = entries
        .iter()
        .filter(|e| max_depth.is_none_or(|max| e.level <= max))
        .collect();
    if filtered.is_empty() {
        // No headings match the depth window: emit nothing.
        return;
    }
    out.push_str("<nav class=\"toc\"><ul>\n");
    let mut prev_level = filtered[0].level;
    let mut open_uls = 1usize;
    let mut open_item = false;
    for entry in &filtered {
        if open_item && entry.level <= prev_level {
            out.push_str("</li>\n");
            open_item = false;
        }
        while open_uls > 1 && prev_level > entry.level {
            out.push_str("</ul></li>\n");
            open_uls -= 1;
            prev_level -= 1;
        }
        while prev_level < entry.level && open_uls < 8 {
            if !open_item {
                out.push_str("<li>\n");
            }
            out.push_str("<ul>\n");
            open_uls += 1;
            prev_level += 1;
            open_item = false;
        }
        out.push_str("<li><a href=\"#");
        push_escaped_attr(&entry.id, out);
        out.push_str("\">");
        out.push_str(&escape_text(&entry.text));
        out.push_str("</a>");
        open_item = true;
        prev_level = entry.level;
    }
    if open_item {
        out.push_str("</li>\n");
    }
    while open_uls > 1 {
        out.push_str("</ul></li>\n");
        open_uls -= 1;
    }
    out.push_str("</ul></nav>\n");
}

/// Validate and split a GitHub alert: a blockquote whose first block is a
/// paragraph starting with `[!TAG]` (NOTE/TIP/IMPORTANT/WARNING/CAUTION,
/// case-insensitive). Returns the css tag, the human label, and the body
/// blocks: the marker paragraph minus its marker prefix, plus any following
/// blocks. Unknown tags and non-conforming shapes return None (plain quote).
fn alert_body(inner: &[Block]) -> Option<(&'static str, &'static str, Vec<Block>)> {
    crate::ast::alert_body(inner)
}

/// Index GFM footnote definitions in document order (container-aware), keeping
/// the first body for each id. Both references and emitted note bodies perform
/// logarithmic lookups instead of repeatedly scanning every definition.
/// Run lazily: references may precede definitions, so the first lookup indexes
/// the whole tree, while reference-free documents never allocate the index.
fn collect_footnote_defs(blocks: &[Block]) -> BTreeMap<&str, &[Block]> {
    let mut defs = BTreeMap::new();
    fn walk<'a>(blocks: &'a [Block], defs: &mut BTreeMap<&'a str, &'a [Block]>) {
        for block in blocks {
            match block {
                Block::FootnoteDefinition { id, blocks: inner } => {
                    defs.entry(id.as_str()).or_insert(inner.as_slice());
                    // Nested definitions remain discoverable even inside a
                    // duplicate outer definition, matching the original walk.
                    walk(inner, defs);
                }
                Block::BlockQuote(inner) => walk(inner, defs),
                Block::List(list) => {
                    for item in &list.items {
                        walk(&item.blocks, defs);
                    }
                }
                _ => {}
            }
        }
    }
    walk(blocks, &mut defs);
    defs
}

/// Render the trailing notes section for every footnote that was referenced
/// (numbered) during the body walk. Unreferenced definitions are omitted.
fn push_footnotes_section<'a>(state: &mut RenderState<'a>, out: &mut String, opts: &HtmlOptions) {
    if state.footnote_order.is_empty() {
        return;
    }
    // Definitions are outside the document body outline. A note heading must
    // not consume an automatic TOC when the body has no heading of its own.
    state.automatic_toc = false;
    out.push_str("<section class=\"footnotes\"");
    if state.epub_notes {
        out.push_str(" epub:type=\"endnotes\" role=\"doc-endnotes\" aria-label=\"Notes\"");
    }
    out.push_str(">\n<ol>\n");
    // Walk by index so a reference discovered while rendering a note body
    // (GFM: notes can cite other notes) is appended and emitted too. Cloning
    // `footnote_order` first dropped those nested ids: `href="#fn-2"` with
    // no matching `<li>`.
    if state.epub_notes {
        // A later note can cite an earlier one, even in a cycle. Finish the
        // actual body walk before writing return links. Each body is rendered
        // once and held only until its list item is appended to the chapter.
        let mut bodies = Vec::new();
        while bodies.len() < state.footnote_order.len() {
            let idx = bodies.len();
            let mut body = String::new();
            push_footnote_body(state, &mut body, opts, idx);
            bodies.push(body);
        }
        for (idx, body) in bodies.into_iter().enumerate() {
            out.push_str(&body);
            let count = state.epub_citation_counts[idx];
            for occurrence in 1..=count {
                push_note_backlink(state, out, idx + 1, occurrence, count);
            }
            out.push_str("\n</li>\n");
        }
    } else {
        let mut idx = 0usize;
        while idx < state.footnote_order.len() {
            push_footnote_body(state, out, opts, idx);
            push_note_backlink(state, out, idx + 1, 1, 1);
            out.push_str("\n</li>\n");
            idx += 1;
        }
    }
    out.push_str("</ol>\n</section>\n");
}

fn push_footnote_body(
    state: &mut RenderState<'_>,
    out: &mut String,
    opts: &HtmlOptions,
    idx: usize,
) {
    let id = state.footnote_order[idx].clone();
    let number = idx + 1;
    // Copy only the document-owned slice before mutably rendering state.
    let Some(blocks) = state.footnote_defs.get(id.as_str()).copied() else {
        return;
    };
    out.push_str("<li id=\"");
    push_escaped_attr(state.id_prefix, out);
    if let Some(anchor) = state.note_anchors.as_ref().and_then(|a| a.body(number)) {
        push_escaped_attr(anchor, out);
    } else {
        out.push_str("fn-");
        push_escaped_attr(&id, out);
    }
    out.push('"');
    if state.epub_notes {
        // Native li semantics are retained: doc-endnote is deprecated and
        // doc-footnote would be redundant inside a doc-endnotes section.
        out.push_str(" epub:type=\"endnote\"");
    }
    out.push('>');
    render_blocks(blocks, out, opts, state);
}

fn push_note_backlink(
    state: &RenderState<'_>,
    out: &mut String,
    number: usize,
    occurrence: usize,
    count: usize,
) {
    out.push_str(" <a class=\"footnote-backref\" href=\"#");
    push_fragment_identifier(state.id_prefix, out);
    if let Some(anchor) = state
        .note_anchors
        .as_ref()
        .and_then(|a| a.reference(number))
    {
        push_fragment_identifier(anchor, out);
    } else {
        out.push_str("fnref-");
        push_u64(out, number as u64);
    }
    push_citation_suffix(out, occurrence);
    out.push('"');
    if state.epub_notes {
        out.push_str(
            " epub:type=\"backlink\" role=\"doc-backlink\" aria-label=\"Back to reference ",
        );
        push_usize(out, number);
        if count > 1 {
            out.push_str(", occurrence ");
            push_usize(out, occurrence);
        }
        out.push('"');
    }
    out.push_str(">\u{21a9}");
    if count > 1 {
        push_usize(out, occurrence);
    }
    out.push_str("</a>");
}

// Renderer-generated heading slugs and first-citation IDs contain no dots.
// Appending the occurrence to the allocated first ID keeps each return
// target distinct, even when a heading owns the usual fnref-N spelling.
fn push_citation_suffix(out: &mut String, occurrence: usize) {
    if occurrence > 1 {
        out.push('.');
        push_usize(out, occurrence);
    }
}

/// Render one footnote reference. Outside links, its superscript number links
/// to the notes entry; inside links, the enclosing anchor keeps its destination.
/// The first reference always carries the return anchor, and undefined notes
/// stay literal text.
fn render_footnote_ref(id: &str, out: &mut String, state: &mut RenderState<'_>) {
    let Some((number, first)) = state.footnote_number(id) else {
        out.push_str("[^");
        out.push_str(&escape_text(id));
        out.push(']');
        return;
    };
    let occurrence = if state.epub_notes {
        if first {
            state.epub_citation_counts.push(0);
        }
        let count = &mut state.epub_citation_counts[number - 1];
        *count += 1;
        *count
    } else {
        1
    };
    out.push_str("<sup class=\"footnote-ref\"");
    if first || state.epub_notes {
        out.push_str(" id=\"");
        push_escaped_attr(state.id_prefix, out);
        if let Some(anchor) = state
            .note_anchors
            .as_ref()
            .and_then(|a| a.reference(number))
        {
            push_escaped_attr(anchor, out);
        } else {
            out.push_str("fnref-");
            push_u64(out, number as u64);
        }
        push_citation_suffix(out, occurrence);
        out.push('"');
    }
    out.push('>');
    let linked = !state.in_link && !state.raw_html.has_open_link();
    if linked {
        out.push_str("<a href=\"#");
        push_fragment_identifier(state.id_prefix, out);
        if let Some(anchor) = state.note_anchors.as_ref().and_then(|a| a.body(number)) {
            push_fragment_identifier(anchor, out);
        } else {
            out.push_str("fn-");
            push_fragment_identifier(id, out);
        }
        out.push('"');
        if state.epub_notes {
            out.push_str(" epub:type=\"noteref\" role=\"doc-noteref\"");
        }
        out.push('>');
    }
    push_u64(out, number as u64);
    if linked {
        out.push_str("</a>");
    }
    out.push_str("</sup>");
}

/// Emit highlighted code: one `<span class="tok-...">` per classified token;
/// plain tokens are escaped text with no wrapping span. Every token is
/// escaped: a token kind says nothing about its bytes (the HTML lexer reports
/// a whole `<!...>` or `<?...?>` construct as one keyword).
fn emit_highlighted_spans(code: &str, out: &mut String, spans: &[Span]) {
    for span in spans.iter().copied() {
        let text = code.get(span.start..span.end).unwrap_or("");
        match span.kind.css_class() {
            Some(cls) => {
                out.push_str("<span class=\"");
                out.push_str(cls);
                out.push_str("\">");
                push_escaped_text(text, out);
                out.push_str("</span>");
            }
            None => push_escaped_text(text, out),
        }
    }
}

fn push_escaped_text(s: &str, out: &mut String) {
    if s.is_empty() {
        return;
    }
    // Text nodes only need `&`, `<`, and `>` escaped. Writing into the caller's
    // buffer avoids a temporary allocation for strings that contain escapes.
    let bytes = s.as_bytes();
    let mut start = 0;
    while let Some(rel) = crate::scanner::find_html_text_escape(&bytes[start..]) {
        let pos = start + rel;
        out.push_str(&s[start..pos]);
        match bytes[pos] {
            b'&' => out.push_str("&amp;"),
            b'<' => out.push_str("&lt;"),
            b'>' => out.push_str("&gt;"),
            _ => {}
        }
        start = pos + 1;
    }
    out.push_str(&s[start..]);
}

fn escape_text(s: &str) -> Cow<'_, str> {
    // Text nodes only need `&`, `<`, and `>` escaped. Quotes stay literal in
    // text content, so quote-only strings can borrow the input unchanged.
    let bytes = s.as_bytes();
    if crate::scanner::find_html_text_escape(bytes).is_none() {
        return Cow::Borrowed(s);
    }
    let mut o = String::with_capacity(s.len());
    push_escaped_text(s, &mut o);
    Cow::Owned(o)
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn escape_attr(s: &str) -> Cow<'_, str> {
    // The attribute escape set (`& < > "`) is exactly the scanner's
    // `find_html_escape` set, so bulk-copy clean runs and escape each special.
    // All specials are ASCII, so byte indexing is UTF-8-safe.
    let bytes = s.as_bytes();
    if crate::scanner::find_html_escape(bytes).is_none() {
        return Cow::Borrowed(s);
    }
    let mut o = String::with_capacity(s.len());
    push_escaped_attr(s, &mut o);
    Cow::Owned(o)
}

fn push_escaped_attr(s: &str, out: &mut String) {
    if s.is_empty() {
        return;
    }
    let bytes = s.as_bytes();
    let mut start = 0;
    while let Some(rel) = crate::scanner::find_html_escape(&bytes[start..]) {
        let pos = start + rel;
        out.push_str(&s[start..pos]);
        match bytes[pos] {
            b'&' => out.push_str("&amp;"),
            b'<' => out.push_str("&lt;"),
            b'>' => out.push_str("&gt;"),
            b'"' => out.push_str("&quot;"),
            _ => {}
        }
        start = pos + 1;
    }
    out.push_str(&s[start..]);
}

const URL_CHAR_KIND: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut b = 0u8;
    loop {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'*'
                    | b'\''
                    | b'('
                    | b')'
                    | b';'
                    | b':'
                    | b'@'
                    | b'='
                    | b'+'
                    | b'$'
                    | b','
                    | b'/'
                    | b'?'
                    | b'#'
            )
        {
            table[b as usize] = 1;
        } else if b == b'&' {
            table[b as usize] = 2;
        } else if b == b'%' {
            table[b as usize] = 3;
        }
        if b == 255 {
            break;
        }
        b += 1;
    }
    table
};

/// Encode a generated anchor's literal identifier as URL-fragment bytes.
/// Unlike an authored URL, an identifier's `%HH` is literal source text:
/// preserving that escape would navigate to a different DOM ID. Restricting
/// the output to unreserved bytes also keeps markup, URL delimiters and text
/// fragment directives from changing its meaning in HTML and EPUB readers.
fn push_fragment_identifier(id: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
}

fn push_escaped_url(s: &str, out: &mut String) {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut clean_start = 0usize;
    const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    while i < bytes.len() {
        let b = bytes[i];
        let kind = URL_CHAR_KIND[b as usize];
        if kind == 1 {
            i += 1;
            continue;
        }
        if clean_start < i {
            out.push_str(&s[clean_start..i]);
        }
        match kind {
            2 => {
                out.push_str("&amp;");
                i += 1;
                clean_start = i;
            }
            3 => {
                if i + 2 < bytes.len()
                    && bytes[i + 1].is_ascii_hexdigit()
                    && bytes[i + 2].is_ascii_hexdigit()
                {
                    out.push_str(&s[i..i + 3]);
                    i += 3;
                } else {
                    out.push('%');
                    out.push(HEX_DIGITS[(b >> 4) as usize] as char);
                    out.push(HEX_DIGITS[(b & 0x0F) as usize] as char);
                    i += 1;
                }
                clean_start = i;
            }
            _ => {
                out.push('%');
                out.push(HEX_DIGITS[(b >> 4) as usize] as char);
                out.push(HEX_DIGITS[(b & 0x0F) as usize] as char);
                i += 1;
                clean_start = i;
            }
        }
    }
    if clean_start < bytes.len() {
        out.push_str(&s[clean_start..]);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UrlContext {
    Link,
    Image,
}

enum UrlScheme<'a> {
    None,
    Scheme(&'a str),
    Suspicious,
}

fn safe_url(url: &str, context: UrlContext) -> Option<&str> {
    let trimmed = url.trim_matches(|c: char| c.is_ascii_whitespace() || c.is_control());
    if trimmed.is_empty() && matches!(context, UrlContext::Image) {
        return None;
    }
    match url_scheme(trimmed) {
        UrlScheme::None => Some(trimmed),
        UrlScheme::Scheme(scheme) if allowed_url_scheme(scheme, context) => Some(trimmed),
        UrlScheme::Scheme(_) | UrlScheme::Suspicious => None,
    }
}

fn url_scheme(url: &str) -> UrlScheme<'_> {
    let mut skipped_gap = false;
    for (idx, byte) in url.bytes().enumerate() {
        if matches!(byte, b'/' | b'?' | b'#' | b'(' | b')' | b'\\') {
            return UrlScheme::None;
        }
        if byte == b':' {
            let scheme = &url[..idx];
            if skipped_gap {
                return UrlScheme::Suspicious;
            }
            if valid_url_scheme(scheme) {
                return UrlScheme::Scheme(scheme);
            }
            return UrlScheme::Suspicious;
        }
        if byte.is_ascii_whitespace() || byte.is_ascii_control() {
            skipped_gap = true;
        }
    }
    UrlScheme::None
}

fn valid_url_scheme(scheme: &str) -> bool {
    let Some((&first, rest)) = scheme.as_bytes().split_first() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && rest
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

fn allowed_url_scheme(scheme: &str, context: UrlContext) -> bool {
    match context {
        UrlContext::Link => {
            !scheme.eq_ignore_ascii_case("javascript")
                && !scheme.eq_ignore_ascii_case("vbscript")
                && !scheme.eq_ignore_ascii_case("data")
                && !scheme.eq_ignore_ascii_case("file")
        }
        UrlContext::Image => {
            scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
        }
    }
}

/// The default, dependency-free, gorgeous stylesheet.
fn default_css(doc: &Document, opts: &HtmlOptions) -> String {
    let embedded = embedded_font_css(
        doc,
        &opts.theme,
        &opts.font_assets,
        opts.html_font_format,
        opts.font_embedding,
    );
    default_css_with_fonts(opts, embedded)
}

fn default_css_with_fonts(opts: &HtmlOptions, embedded: EmbeddedFontCss) -> String {
    let theme = &opts.theme;
    let cjk_family = if embedded.has_cjk {
        "\"FMD CJK\", "
    } else {
        ""
    };
    let body_font = if embedded.has_body {
        format!("\"FMD Body\", {cjk_family}{}", theme.body_font_stack())
    } else {
        format!("{cjk_family}{}", theme.body_font_stack())
    };
    let mono_font = if embedded.has_mono {
        format!("\"FMD Mono\", {cjk_family}{}", theme.mono_font_stack())
    } else {
        format!("{cjk_family}{}", theme.mono_font_stack())
    };
    let colors = theme.effective_colors(false, false);
    let spacing = &theme.spacing;

    let emit_dark = theme.automatic_dark_mode();
    let tokens = token_css(theme.code_colors(colors), false);
    let token_dark = if emit_dark {
        token_css(theme.code_colors(&theme.dark_colors), true)
    } else {
        String::new()
    };

    let color_vars_capacity = color_vars_capacity(colors);
    let dark_capacity = if emit_dark {
        dark_mode_css_capacity(&theme.dark_colors)
    } else {
        0
    };
    let line_height = css_num(spacing.line_height);
    let pad_y = css_num(spacing.table_cell_padding_y_em);
    let pad_x = css_num(spacing.table_cell_padding_x_em);
    let mut css = String::with_capacity(
        embedded.css.len()
            + color_vars_capacity
            + body_font.len()
            + mono_font.len()
            + BASE_CSS.len()
            + tokens.len()
            + dark_capacity
            + token_dark.len()
            + 256,
    );
    css.push_str(&embedded.css);
    push_color_vars(&mut css, colors);
    css.push_str("\n:root { --fmd-base: ");
    push_u64(&mut css, u64::from(spacing.base_px));
    css.push_str("px; --fmd-measure: ");
    push_u64(&mut css, u64::from(spacing.max_width_px));
    css.push_str("px; --fmd-line-height: ");
    css.push_str(&line_height);
    css.push_str("; --fmd-radius: ");
    push_u64(&mut css, u64::from(spacing.radius_px));
    css.push_str("px; --fmd-table-pad-y: ");
    css.push_str(&pad_y);
    css.push_str("em; --fmd-table-pad-x: ");
    css.push_str(&pad_x);
    css.push_str("em; --fmd-font-body: ");
    css.push_str(&body_font);
    css.push_str("; --fmd-font-mono: ");
    css.push_str(&mono_font);
    css.push_str("; }\n");
    css.push_str(BASE_CSS);
    css.push('\n');
    css.push_str(&tokens);
    if theme.appearance.is_high_contrast() {
        css.push_str(".tok-kw { font-weight: bold; }\n");
    }
    css.push('\n');
    if emit_dark {
        push_dark_mode_css(&mut css, &theme.dark_colors);
    }
    css.push_str(&token_dark);
    css
}

fn color_vars_capacity(colors: &ThemeColors) -> usize {
    512 + css_token_capacity(&colors.fg)
        + css_token_capacity(&colors.fg_muted)
        + css_token_capacity(&colors.bg)
        + css_token_capacity(&colors.bg_subtle)
        + css_token_capacity(&colors.border)
        + css_token_capacity(&colors.border_muted)
        + css_token_capacity(&colors.code_bg)
        + css_token_capacity(&colors.stripe)
        + css_token_capacity(&colors.quote_fg)
        + css_token_capacity(&colors.quote_bar)
        + css_token_capacity(&colors.accent)
        + css_token_capacity(&colors.selection_bg)
        + css_token_capacity(&colors.selection_fg)
        + css_token_capacity(&colors.search_match_bg)
        + css_token_capacity(&colors.search_match_fg)
        + css_token_capacity(&colors.directory_border)
        + css_token_capacity(&colors.diagnostic_error)
        + css_token_capacity(&colors.diagnostic_warning)
        + css_token_capacity(&colors.diagnostic_info)
}

fn dark_mode_css_capacity(colors: &ThemeColors) -> usize {
    64 + color_vars_capacity(colors)
}

fn css_token_capacity(s: &str) -> usize {
    s.len().max(CSS_TOKEN_FALLBACK.len())
}

fn push_color_vars(css: &mut String, colors: &ThemeColors) {
    css.push_str(":root {\n");
    push_color_var(css, "--fmd-fg", &colors.fg);
    push_color_var(css, "--fmd-fg-muted", &colors.fg_muted);
    push_color_var(css, "--fmd-bg", &colors.bg);
    push_color_var(css, "--fmd-bg-subtle", &colors.bg_subtle);
    push_color_var(css, "--fmd-border", &colors.border);
    push_color_var(css, "--fmd-border-muted", &colors.border_muted);
    push_color_var(css, "--fmd-code-bg", &colors.code_bg);
    push_color_var(css, "--fmd-stripe", &colors.stripe);
    push_color_var(css, "--fmd-quote-fg", &colors.quote_fg);
    push_color_var(css, "--fmd-quote-bar", &colors.quote_bar);
    push_color_var(css, "--fmd-accent", &colors.accent);
    push_color_var(css, "--fmd-selection-bg", &colors.selection_bg);
    push_color_var(css, "--fmd-selection-fg", &colors.selection_fg);
    push_color_var(css, "--fmd-search-match-bg", &colors.search_match_bg);
    push_color_var(css, "--fmd-search-match-fg", &colors.search_match_fg);
    push_color_var(css, "--fmd-directory-border", &colors.directory_border);
    push_color_var(css, "--fmd-diagnostic-error", &colors.diagnostic_error);
    push_color_var(css, "--fmd-diagnostic-warning", &colors.diagnostic_warning);
    push_color_var(css, "--fmd-diagnostic-info", &colors.diagnostic_info);
    css.push('}');
}

fn push_color_var(css: &mut String, name: &str, value: &str) {
    css.push_str("  ");
    css.push_str(name);
    css.push_str(": ");
    push_css_token(css, value);
    css.push_str(";\n");
}

fn push_dark_mode_css(css: &mut String, colors: &ThemeColors) {
    css.push_str("\n@media (prefers-color-scheme: dark) {\n  ");
    push_color_vars(css, colors);
    css.push_str("\n}\n");
}

const CSS_TOKEN_FALLBACK: &str = "initial";

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn css_token(s: &str) -> String {
    let mut out = String::with_capacity(css_token_capacity(s));
    push_css_token(&mut out, s);
    out
}

fn push_css_token(out: &mut String, s: &str) {
    let start_len = out.len();
    for c in s.chars() {
        if c.is_ascii_alphanumeric()
            || matches!(
                c,
                '#' | '-' | '_' | ',' | '.' | '%' | '(' | ')' | ' ' | '/' | '"'
            )
        {
            out.push(c);
        }
    }
    if out[start_len..].trim().is_empty() {
        out.truncate(start_len);
        out.push_str(CSS_TOKEN_FALLBACK);
    }
}

fn css_num(value: f32) -> String {
    // A non-finite value (NaN/inf) would serialize to `NaN`/`inf`, which is an
    // invalid CSS token. A library caller can put such a value in a directly
    // constructed theme, so fold it to `0` (matching the PDF writer's
    // non-finite handling) rather than emitting a broken declaration.
    if !value.is_finite() {
        return "0".to_string();
    }
    let mut s = format!("{value:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s.is_empty() { "0".to_string() } else { s }
}

#[derive(Default)]
struct FontUsage {
    body_regular: FontCharSet,
    body_bold: FontCharSet,
    body_italic: FontCharSet,
    body_bold_italic: FontCharSet,
    mono: FontCharSet,
    /// Shared pure word→mask memo for every charset's bulk `extend_text`.
    word_memo: CharsetWordMemo,
}

#[derive(Default)]
struct FontCharSet {
    ascii_mask: u128,
    non_ascii: BTreeSet<char>,
}

impl FontCharSet {
    fn is_empty(&self) -> bool {
        self.ascii_mask == 0 && self.non_ascii.is_empty()
    }

    fn insert(&mut self, ch: char) {
        if ch.is_ascii() {
            self.ascii_mask |= ascii_char_mask(ch as u8);
        } else {
            self.non_ascii.insert(ch);
        }
    }

    /// Fold every character of `text` into the charset: ASCII bytes via the
    /// bitset, non-ASCII chars into the ordered set. Contract-preserving bulk
    /// form: pure-ASCII 8-byte words are folded through `memo` (a pure
    /// word→mask cache), and after each non-ASCII char the bulk ASCII scan
    /// resumes instead of degrading to per-char inserts for the whole tail.
    /// The resulting bitset and `non_ascii` set are identical to the per-char
    /// reference for identical input, whatever the memo state.
    fn extend_text(&mut self, text: &str, memo: &mut CharsetWordMemo) {
        if text.len() < CHARSET_MEMO_MIN_TEXT {
            for ch in text.chars() {
                self.insert(ch);
            }
            return;
        }
        memo.ensure();
        let mut rest = text;
        'segments: while !rest.is_empty() {
            let bytes = rest.as_bytes();
            let mut mask = 0u128;
            let mut words = 0usize;
            for chunk in bytes.as_chunks::<8>().0 {
                let mut buf = [0u8; 8];
                buf.copy_from_slice(chunk);
                let word = u64::from_le_bytes(buf);
                if word & NON_ASCII_BYTES != 0 {
                    break;
                }
                mask |= memo.word_mask(word);
                words += 1;
            }
            for (offset, &byte) in bytes[words * 8..].iter().enumerate() {
                if byte.is_ascii() {
                    mask |= ascii_char_mask(byte);
                } else {
                    self.ascii_mask |= mask;
                    let pos = words * 8 + offset;
                    // `pos` sits on a UTF-8 lead byte (first non-ASCII byte of
                    // a char-boundary-aligned segment), so this is always
                    // `Some`; the `None` arm is an unreachable safety valve.
                    let ch = match rest[pos..].chars().next() {
                        Some(ch) => ch,
                        None => return,
                    };
                    self.non_ascii.insert(ch);
                    rest = &rest[pos + ch.len_utf8()..];
                    continue 'segments;
                }
            }
            self.ascii_mask |= mask;
            return;
        }
    }

    #[cfg(test)]
    #[cfg_attr(coverage_nightly, coverage(off))]
    fn extend_text_slow_reference(&mut self, text: &str) {
        for ch in text.chars() {
            self.insert(ch);
        }
    }

    fn to_chars(&self) -> Vec<char> {
        let mut chars =
            Vec::with_capacity(self.non_ascii.len() + self.ascii_mask.count_ones() as usize);
        let mut mask = self.ascii_mask;
        while mask != 0 {
            let idx = mask.trailing_zeros() as u8;
            chars.push(char::from(idx));
            mask &= mask - 1;
        }
        chars.extend(self.non_ascii.iter().copied());
        chars
    }
}

/// Every byte of `word` has the high bit set — mask for "word contains a
/// non-ASCII byte".
const NON_ASCII_BYTES: u64 = 0x8080_8080_8080_8080;

/// Runs shorter than this never touch the word memo (the per-char fold is
/// already cheap for them and they must not trigger the memo allocation).
const CHARSET_MEMO_MIN_TEXT: usize = 16;

/// Direct-mapped memo for the pure function "OR of `ascii_char_mask(byte)`
/// over the 8 bytes of an all-ASCII word". Entries store `!word` as the key
/// so an all-zero (freshly `alloc_zeroed`) slot never matches: a stored word
/// is always < 2^63 (its top byte is ASCII), hence `!word` always has the top
/// bit set and can never equal 0. Pure-function cache: hits and misses fold
/// the exact same mask, so charset contents and ordering are unaffected.
#[derive(Default)]
struct CharsetWordMemo {
    keys: Box<[u64]>,
    vals: Box<[u128]>,
}

impl CharsetWordMemo {
    const BITS: u32 = 12;
    const LEN: usize = 1 << Self::BITS;

    #[inline]
    fn ensure(&mut self) {
        if self.keys.is_empty() {
            self.keys = vec![0u64; Self::LEN].into_boxed_slice();
            self.vals = vec![0u128; Self::LEN].into_boxed_slice();
        }
    }

    #[inline]
    fn word_mask(&mut self, word: u64) -> u128 {
        let idx = (word.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (u64::BITS - Self::BITS)) as usize;
        let stored = !word;
        if self.keys[idx] != stored {
            let mut bits = 0u128;
            for &byte in word.to_le_bytes().iter() {
                bits |= ascii_char_mask(byte);
            }
            self.keys[idx] = stored;
            self.vals[idx] = bits;
        }
        self.vals[idx]
    }
}

fn ascii_char_mask(byte: u8) -> u128 {
    debug_assert!(byte < 128);
    ASCII_CHAR_MASKS[byte as usize]
}

const ASCII_CHAR_MASKS: [u128; 256] = ascii_char_masks();

const fn ascii_char_masks() -> [u128; 256] {
    let mut masks = [0u128; 256];
    let mut idx = 0usize;
    while idx < 128 {
        masks[idx] = 1u128 << idx;
        idx += 1;
    }
    masks
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
}

impl InlineStyle {
    const fn bold(self) -> Self {
        Self {
            bold: true,
            italic: self.italic,
        }
    }

    const fn italic(self) -> Self {
        Self {
            bold: self.bold,
            italic: true,
        }
    }
}

struct EmbeddedFontCss {
    css: String,
    has_body: bool,
    has_mono: bool,
    has_cjk: bool,
}

#[derive(Clone, Copy)]
struct HtmlFontFace<'a> {
    bytes: &'a [u8],
    parsed: Option<&'static Font>,
    slot: FontAssetSlot,
    /// `Some` for host-supplied (or VF-shared) bytes: instance at this CSS
    /// weight when the face has a `wght` axis. Bundled static faces are `None`.
    instance_weight: Option<u16>,
}

fn embedded_font_css(
    doc: &Document,
    theme: &Theme,
    font_assets: &FontAssets,
    format: crate::HtmlFontFormat,
    embedding: FontEmbedding,
) -> EmbeddedFontCss {
    let mut usage = collect_font_usage(doc);
    usage.add_stability_seed();

    let mut css = String::new();
    let mut has_body = false;
    let mut has_mono = false;
    // One LZ77 scratch shared by every woff1-wrapped face (and every table
    // within each face): the compress.rs generation-base scheme makes reuse
    // byte-identical to a fresh scratch per call, so this only skips the
    // per-call table regrowth across the five faces.
    let mut woff_scratch = crate::compress::ZlibCompressScratch::new();
    let mut woff2_scratch = crate::brotli::BrotliCompressScratch::new();

    push_font_face(
        &mut css,
        "FMD Body",
        "normal",
        "400",
        body_font_face(font_assets, theme.font, FontStyle::Regular),
        &usage.body_regular,
        format,
        embedding,
        &mut woff_scratch,
        &mut woff2_scratch,
    );
    has_body |= !usage.body_regular.is_empty();

    push_font_face(
        &mut css,
        "FMD Body",
        "normal",
        "700",
        body_font_face(font_assets, theme.font, FontStyle::Bold),
        &usage.body_bold,
        format,
        embedding,
        &mut woff_scratch,
        &mut woff2_scratch,
    );
    has_body |= !usage.body_bold.is_empty();

    push_font_face(
        &mut css,
        "FMD Body",
        "italic",
        "400",
        body_font_face(font_assets, theme.font, FontStyle::Italic),
        &usage.body_italic,
        format,
        embedding,
        &mut woff_scratch,
        &mut woff2_scratch,
    );
    has_body |= !usage.body_italic.is_empty();

    push_font_face(
        &mut css,
        "FMD Body",
        "italic",
        "700",
        body_font_face(font_assets, theme.font, FontStyle::BoldItalic),
        &usage.body_bold_italic,
        format,
        embedding,
        &mut woff_scratch,
        &mut woff2_scratch,
    );
    has_body |= !usage.body_bold_italic.is_empty();

    push_font_face(
        &mut css,
        "FMD Mono",
        "normal",
        "400",
        mono_font_face(font_assets, FontStyle::Regular),
        &usage.mono,
        format,
        embedding,
        &mut woff_scratch,
        &mut woff2_scratch,
    );
    has_mono |= !usage.mono.is_empty();

    // Use one shared fallback for CJK text in every semantic style. Its cmap
    // contains only this document's covered characters in compact snapshots,
    // and its family stays after the user's primary faces in the CSS stack.
    // The static range gate decides first, so documents without CJK text never
    // parse the ~9.9 MB face.
    let mut has_cjk = false;
    let used_sets = [
        &usage.body_regular,
        &usage.body_bold,
        &usage.body_italic,
        &usage.body_bold_italic,
        &usage.mono,
    ];
    let wants_cjk = used_sets
        .iter()
        .any(|used| used.non_ascii.iter().any(|&ch| fonts::cjk_face_may_map(ch)));
    if wants_cjk && let Some(Ok((font, _))) = fonts::cjk_font() {
        let mut chars = FontCharSet::default();
        for used in used_sets {
            for &ch in &used.non_ascii {
                if font.glyph_index(ch) != 0 {
                    chars.insert(ch);
                }
            }
        }
        if !chars.is_empty() {
            push_font_face(
                &mut css,
                "FMD CJK",
                "normal",
                "400",
                HtmlFontFace {
                    bytes: font.as_sfnt(),
                    parsed: Some(font),
                    slot: FontAssetSlot::BodyRegular,
                    instance_weight: None,
                },
                &chars,
                format,
                embedding,
                &mut woff_scratch,
                &mut woff2_scratch,
            );
            has_cjk = true;
        }
    }

    EmbeddedFontCss {
        css,
        has_body,
        has_mono,
        has_cjk,
    }
}

fn body_font_face(
    font_assets: &FontAssets,
    family: crate::FontFamily,
    style: FontStyle,
) -> HtmlFontFace<'_> {
    let slot = match style {
        FontStyle::Regular => FontAssetSlot::BodyRegular,
        FontStyle::Bold => FontAssetSlot::BodyBold,
        FontStyle::Italic => FontAssetSlot::BodyItalic,
        FontStyle::BoldItalic => FontAssetSlot::BodyBoldItalic,
    };
    html_font_face(
        slot,
        font_assets.resolved_bytes(slot),
        font_assets.effective_weight(slot),
        || fonts::body_bytes(family, style),
        || fonts::body_font(family, style).ok(),
    )
}

fn mono_font_face(font_assets: &FontAssets, style: FontStyle) -> HtmlFontFace<'_> {
    html_font_face(
        FontAssetSlot::MonoRegular,
        font_assets.resolved_bytes(FontAssetSlot::MonoRegular),
        font_assets.effective_weight(FontAssetSlot::MonoRegular),
        || fonts::mono_bytes(style),
        || fonts::mono_font(style).ok(),
    )
}

fn html_font_face<'a>(
    slot: FontAssetSlot,
    custom_bytes: Option<&'a [u8]>,
    weight: u16,
    default_bytes: impl FnOnce() -> &'static [u8],
    default_font: impl FnOnce() -> Option<&'static Font>,
) -> HtmlFontFace<'a> {
    match custom_bytes {
        Some(bytes) => HtmlFontFace {
            bytes,
            parsed: None,
            slot,
            instance_weight: Some(weight),
        },
        None => HtmlFontFace {
            bytes: default_bytes(),
            parsed: default_font(),
            slot,
            instance_weight: None,
        },
    }
}

impl FontUsage {
    fn body_slot(&mut self, style: InlineStyle) -> &mut FontCharSet {
        match (style.bold, style.italic) {
            (false, false) => &mut self.body_regular,
            (true, false) => &mut self.body_bold,
            (false, true) => &mut self.body_italic,
            (true, true) => &mut self.body_bold_italic,
        }
    }

    fn add_body_text(&mut self, text: &str, style: InlineStyle) {
        let slot = match (style.bold, style.italic) {
            (false, false) => &mut self.body_regular,
            (true, false) => &mut self.body_bold,
            (false, true) => &mut self.body_italic,
            (true, true) => &mut self.body_bold_italic,
        };
        slot.extend_text(text, &mut self.word_memo);
    }

    fn add_html_text(&mut self, html: &str, style: InlineStyle) {
        // Preserve source coverage, including literal image descriptions and
        // attributes, while also keeping the characters that entity references
        // actually paint. The sanitizer uses the same entity decoder as the
        // renderer; declining URLs exposes decoded image alt text as prose.
        self.add_body_text(html, style);
        if html.contains('&') {
            let mut rendered = String::new();
            crate::safe_html::Sanitizer::default()
                .feed(html, 0, &mut rendered, &mut |_, _, _| false);
            self.add_body_text(&crate::safe_html::visible_text(&rendered), style);
        }
    }

    fn add_mono_text(&mut self, text: &str) {
        self.mono.extend_text(text, &mut self.word_memo);
    }

    fn add_soft_break(&mut self, style: InlineStyle) {
        self.body_slot(style).insert(' ');
    }

    fn add_stability_seed(&mut self) {
        let memo = &mut self.word_memo;
        add_seed_if_used(&mut self.body_regular, memo);
        add_seed_if_used(&mut self.body_bold, memo);
        add_seed_if_used(&mut self.body_italic, memo);
        add_seed_if_used(&mut self.body_bold_italic, memo);
        add_seed_if_used(&mut self.mono, memo);
    }
}

fn add_seed_if_used(chars: &mut FontCharSet, memo: &mut CharsetWordMemo) {
    if chars.is_empty() {
        return;
    }
    chars.extend_text(HTML_FONT_SEED, memo);
}

fn collect_font_usage(doc: &Document) -> FontUsage {
    let mut usage = FontUsage::default();
    collect_blocks_font_usage(&doc.blocks, &mut usage);
    usage
}

fn collect_blocks_font_usage(blocks: &[Block], usage: &mut FontUsage) {
    for block in blocks {
        match block {
            Block::PageBreak => {}
            Block::FootnoteDefinition { blocks: inner, .. } => {
                collect_blocks_font_usage(inner, usage);
            }
            Block::Heading { inlines, .. } => {
                collect_inlines_font_usage(inlines, usage, InlineStyle::default().bold());
            }
            Block::Paragraph(inlines) => {
                collect_inlines_font_usage(inlines, usage, InlineStyle::default());
            }
            Block::CodeBlock { code, .. } | Block::MathBlock(code) => usage.add_mono_text(code),
            Block::BlockQuote(inner) => collect_blocks_font_usage(inner, usage),
            Block::List(list) => {
                for item in &list.items {
                    collect_blocks_font_usage(&item.blocks, usage);
                }
            }
            Block::DefinitionList(items) => {
                for item in items {
                    for term in &item.terms {
                        collect_inlines_font_usage(term, usage, InlineStyle::default().bold());
                    }
                    for def in &item.definitions {
                        collect_inlines_font_usage(def, usage, InlineStyle::default());
                    }
                }
            }
            Block::Table(table) => {
                for cell in &table.head {
                    collect_inlines_font_usage(cell, usage, InlineStyle::default().bold());
                }
                for row in &table.rows {
                    for cell in row {
                        collect_inlines_font_usage(cell, usage, InlineStyle::default());
                    }
                }
            }
            Block::ThematicBreak => {}
            Block::HtmlBlock(html) => usage.add_html_text(html, InlineStyle::default()),
        }
    }
}

fn collect_inlines_font_usage(inlines: &[Inline], usage: &mut FontUsage, style: InlineStyle) {
    for inl in inlines {
        match inl {
            Inline::FootnoteRef { .. } => {}
            Inline::Text(text) => usage.add_body_text(text, style),
            Inline::Emphasis(children) => {
                collect_inlines_font_usage(children, usage, style.italic())
            }
            Inline::Strong(children) => collect_inlines_font_usage(children, usage, style.bold()),
            Inline::Strikethrough(children)
            | Inline::Link {
                content: children, ..
            } => {
                collect_inlines_font_usage(children, usage, style);
            }
            Inline::Code(text) | Inline::Math(text) | Inline::DisplayMath(text) => {
                usage.add_mono_text(text)
            }
            Inline::Image { alt, .. } => usage.add_body_text(alt, style),
            Inline::SoftBreak | Inline::HardBreak => usage.add_soft_break(style),
            Inline::Html(html) => usage.add_html_text(html, style),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_font_face(
    css: &mut String,
    family: &str,
    style: &str,
    weight: &str,
    font_face: HtmlFontFace<'_>,
    chars: &FontCharSet,
    format: crate::HtmlFontFormat,
    embedding: FontEmbedding,
    woff_scratch: &mut crate::compress::ZlibCompressScratch,
    woff2_scratch: &mut crate::brotli::BrotliCompressScratch,
) {
    if chars.is_empty() {
        return;
    }

    let bytes = if embedding == FontEmbedding::Full {
        // Preserve cmap and the complete layout program: the browser needs
        // their original glyph identities for normalization, substitutions,
        // kerning and mark positioning. Host weight pins still select the
        // same static instance as the existing editable-document path.
        if let Some(weight) = font_face.instance_weight {
            instance_host_font(font_face.slot, font_face.bytes, weight)
                .map_or_else(|_| font_face.bytes.to_vec(), |font| font.as_sfnt().to_vec())
        } else {
            font_face.bytes.to_vec()
        }
    } else {
        let keep = chars.to_chars();
        font_face
            .parsed
            .and_then(|font| subset_html_font(font, &keep))
            .or_else(|| {
                let parsed = if let Some(weight) = font_face.instance_weight {
                    instance_host_font(font_face.slot, font_face.bytes, weight).ok()
                } else {
                    Font::parse(font_face.bytes.to_vec()).ok()
                };
                parsed.and_then(|font| {
                    subset_html_font(&font, &keep).or_else(|| Some(font.as_sfnt().to_vec()))
                })
            })
            .unwrap_or_else(|| font_face.bytes.to_vec())
    };
    push_font_payload(
        css,
        family,
        style,
        weight,
        &bytes,
        format,
        woff_scratch,
        woff2_scratch,
    );
}

fn subset_html_font(font: &Font, keep: &[char]) -> Option<Vec<u8>> {
    if font.has_glyf_outlines() {
        font.subset(keep)
    } else {
        font.try_subset(keep).ok().map(|subset| subset.bytes)
    }
}

#[allow(clippy::too_many_arguments)]
fn push_font_payload(
    css: &mut String,
    family: &str,
    style: &str,
    weight: &str,
    sfnt: &[u8],
    format: crate::HtmlFontFormat,
    woff_scratch: &mut crate::compress::ZlibCompressScratch,
    woff2_scratch: &mut crate::brotli::BrotliCompressScratch,
) {
    let (raw_mime, raw_hint) = if sfnt.starts_with(b"OTTO") {
        ("font/otf", "opentype")
    } else {
        ("font/ttf", "truetype")
    };
    let (payload, mime, format_hint) = match format {
        crate::HtmlFontFormat::Woff2 => {
            match crate::woff2::encode_woff2_with_scratch(sfnt, woff2_scratch) {
                Ok(woff2) => (woff2, "font/woff2", "woff2"),
                Err(_) => (sfnt.to_vec(), raw_mime, raw_hint),
            }
        }
        crate::HtmlFontFormat::Woff1 => {
            match crate::woff1::encode_woff1_with_scratch(sfnt, woff_scratch) {
                Ok(woff) => (woff, "font/woff", "woff"),
                Err(_) => (sfnt.to_vec(), raw_mime, raw_hint),
            }
        }
        crate::HtmlFontFormat::Ttf => (sfnt.to_vec(), raw_mime, raw_hint),
    };
    let encoded_len = base64_encoded_len(payload.len());
    css.reserve(font_face_css_capacity(
        family.len(),
        style.len(),
        weight.len(),
        encoded_len,
    ));
    css.push_str("@font-face {\n");
    css.push_str("  font-family: \"");
    css.push_str(family);
    css.push_str("\";\n  font-style: ");
    css.push_str(style);
    css.push_str(";\n  font-weight: ");
    css.push_str(weight);
    css.push_str(";\n  font-display: swap;\n  src: url(\"data:");
    css.push_str(mime);
    css.push_str(";base64,");
    push_base64_encoded(css, &payload);
    css.push_str("\") format(\"");
    css.push_str(format_hint);
    css.push_str("\");\n}\n");
}

fn font_face_css_capacity(
    family_len: usize,
    style_len: usize,
    weight_len: usize,
    encoded_len: usize,
) -> usize {
    128usize
        .saturating_add(family_len)
        .saturating_add(style_len)
        .saturating_add(weight_len)
        .saturating_add(encoded_len)
}

#[allow(dead_code)]
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(base64_encoded_len(bytes.len()));
    push_base64_encoded(&mut out, bytes);
    out
}

fn base64_encoded_len(byte_len: usize) -> usize {
    byte_len.div_ceil(3) * 4
}

fn push_base64_encoded(out: &mut String, bytes: &[u8]) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let start_len = out.len();
    let mut i = 0usize;
    let full_len = bytes.len() / 3 * 3;
    while i < full_len {
        let b0 = bytes[i];
        let b1 = bytes[i + 1];
        let b2 = bytes[i + 2];

        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
        out.push(TABLE[(((b1 & 0b0000_1111) << 2) | (b2 >> 6)) as usize] as char);
        out.push(TABLE[(b2 & 0b0011_1111) as usize] as char);

        i += 3;
    }
    match bytes.len() - full_len {
        0 => {}
        1 => {
            let b0 = bytes[full_len];
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[((b0 & 0b0000_0011) << 4) as usize] as char);
            out.push('=');
            out.push('=');
        }
        _ => {
            let b0 = bytes[full_len];
            let b1 = bytes[full_len + 1];
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
            out.push(TABLE[((b1 & 0b0000_1111) << 2) as usize] as char);
            out.push('=');
        }
    }
    debug_assert_eq!(out.len() - start_len, base64_encoded_len(bytes.len()));
}

const HTML_FONT_SEED: &str = " \t\n0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz.,;:!?()[]{}<>/\\'\"+-_=*#%&@|`~^•–—“”‘’";

fn token_css(colors: CodeColors<'_>, dark_media: bool) -> String {
    let mut css = String::with_capacity(400);
    css.push('\n');
    if dark_media {
        css.push_str("@media (prefers-color-scheme: dark) {\n");
    }
    for (class, value) in [
        ("kw", colors.keyword),
        ("ty", colors.type_name),
        ("fn", colors.function),
        ("st", colors.string),
        ("nu", colors.number),
        ("cm", colors.comment),
        ("op", colors.number),
    ] {
        if dark_media {
            css.push_str("  ");
        }
        css.push_str(".tok-");
        css.push_str(class);
        css.push_str(" { color: ");
        push_css_token(&mut css, value);
        css.push(';');
        if class == "cm" && !dark_media {
            css.push_str(" font-style: italic;");
        }
        css.push_str(" }\n");
    }
    if dark_media {
        css.push_str("}\n");
    } else {
        css.push_str(".tok-pn { color: inherit; }\n");
    }
    css
}

const BASE_CSS: &str = r#"
*, *::before, *::after { box-sizing: border-box; }
html { -webkit-text-size-adjust: 100%; }
body {
  margin: 0;
  background: var(--fmd-bg);
  color: var(--fmd-fg);
  font-family: var(--fmd-font-body);
  font-size: var(--fmd-base);
  line-height: var(--fmd-line-height);
  font-feature-settings: "kern" 1, "liga" 1, "calt" 1;
  text-rendering: optimizeLegibility;
  -webkit-font-smoothing: antialiased;
  text-wrap: pretty;
  hyphens: auto;
  overflow-wrap: break-word;
}
main.fmd {
  max-width: var(--fmd-measure);
  margin: 0 auto;
  padding: 3rem 1.25rem 6rem;
}
main.fmd > :first-child { margin-top: 0; }

h1, h2, h3, h4, h5, h6 {
  margin: 2.2em 0 0.7em;
  line-height: 1.25;
  font-weight: 650;
  letter-spacing: 0;
}
h1 { font-size: 2.05em; padding-bottom: 0.3em; border-bottom: 1px solid var(--fmd-border-muted); }
h2 { font-size: 1.55em; padding-bottom: 0.3em; border-bottom: 1px solid var(--fmd-border-muted); }
h3 { font-size: 1.27em; }
h4 { font-size: 1.05em; }
h5 { font-size: 0.95em; color: var(--fmd-fg-muted); }
h6 { font-size: 0.88em; color: var(--fmd-fg-muted); }

p { margin: 0 0 1.1em; }
a { color: var(--fmd-accent); text-decoration: none; }
a:hover { text-decoration: underline; text-underline-offset: 2px; }
a:focus-visible {
  outline: 2px solid color-mix(in srgb, var(--fmd-accent), transparent 35%);
  outline-offset: 2px;
  border-radius: 3px;
}

ul, ol { margin: 0 0 1.1em; padding-left: 1.7em; }
li { margin: 0.25em 0; }
li > ul, li > ol { margin: 0.25em 0; }
li.task { list-style: none; margin-left: -1.5em; }
li.task input { margin-right: 0.5em; transform: translateY(1px); }

blockquote {
  margin: 0 0 1.2em;
  padding: 0.25em 1.1em;
  color: var(--fmd-quote-fg);
  border-left: 0.28em solid var(--fmd-quote-bar);
  background: linear-gradient(90deg, var(--fmd-bg-subtle), transparent 60%);
  border-radius: 0 var(--fmd-radius) var(--fmd-radius) 0;
}
blockquote > :last-child { margin-bottom: 0; }

dl { margin: 0 0 1.2em; }
dt { font-weight: 650; margin-top: 0.6em; }
dt:first-child { margin-top: 0; }
dd { margin-left: 1.5em; margin-bottom: 0.5em; }

code {
  font-family: var(--fmd-font-mono);
  font-size: 0.88em;
  background: var(--fmd-code-bg);
  padding: 0.18em 0.4em;
  border-radius: calc(var(--fmd-radius) * 0.75);
}
pre {
  margin: 0 0 1.3em;
  padding: 1em 1.15em;
  background: var(--fmd-code-bg);
  border: 1px solid var(--fmd-border-muted);
  border-radius: calc(var(--fmd-radius) + 2px);
  overflow: auto;
  break-inside: avoid;
  line-height: 1.55;
}
pre code { background: none; padding: 0; font-size: 0.86em; }

hr { height: 1px; border: 0; background: var(--fmd-border); margin: 2.4em 0; }

img { max-width: 100%; border-radius: var(--fmd-radius); }

.table-wrap {
  margin: 0 0 1.4em;
  overflow-x: auto;
  border: 1px solid var(--fmd-border);
  border-radius: calc(var(--fmd-radius) + 2px);
  -webkit-overflow-scrolling: touch;
}
.table-wrap:focus-within {
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--fmd-accent), transparent 82%);
}
.table-wrap:focus-visible {
  outline: 2px solid color-mix(in srgb, var(--fmd-accent), transparent 35%);
  outline-offset: 3px;
}
table {
  border-collapse: collapse;
  width: 100%;
  min-width: 100%;
  margin: 0;
  font-size: 0.95em;
}
thead th {
  background: var(--fmd-bg-subtle);
  font-weight: 650;
  text-align: left;
}
th, td {
  padding: var(--fmd-table-pad-y) var(--fmd-table-pad-x);
  border-bottom: 1px solid var(--fmd-border-muted);
  vertical-align: top;
}
tbody tr:nth-child(even) { background: var(--fmd-stripe); }
tbody tr:last-child td { border-bottom: 0; }

del { color: var(--fmd-fg-muted); }
strong { font-weight: 680; }

@media print {
  body {
    background: #fff;
    color: #000;
    font-size: 11pt;
    line-height: 1.5;
  }
  main.fmd {
    max-width: none;
    padding: 0;
  }
  a {
    color: #000;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  blockquote, pre, table, img {
    break-inside: avoid;
  }
  h1, h2, h3, h4, h5, h6 {
    break-after: avoid;
    color: #000;
  }
  .table-wrap {
    overflow: visible;
    border-color: #999;
  }
  .footnote-ref {
    font-size: 0.75em;
    vertical-align: super;
  }
  .footnote-ref a {
    text-decoration: none;
  }
  .footnotes {
    margin-top: 2em;
    padding-top: 1em;
    border-top: 1px solid #999;
    font-size: 0.875em;
  }
  .footnotes ol {
    padding-left: 1.5em;
  }
  .footnotes li {
    margin: 0.4em 0;
  }
  .footnote-backref {
    text-decoration: none;
    margin-left: 0.25em;
  }
  nav.toc {
    background: var(--fmd-bg, inherit);
    border: 1px solid #ddd;
    border-radius: 6px;
    padding: 0.75em 1em;
  }
  nav.toc ul {
    list-style: none;
    padding-left: 1.25em;
    margin: 0.25em 0;
  }
  nav.toc > ul {
    padding-left: 0;
  }
  nav.toc a {
    text-decoration: none;
  }
  nav.toc a:hover {
    text-decoration: underline;
  }
  aside.callout {
    border: 1px solid #d0d7de;
    border-left-width: 4px;
    border-radius: 6px;
    padding: 0.5em 1em;
    margin: 1em 0;
  }
  aside.callout p.callout-title {
    font-weight: 600;
    margin: 0 0 0.25em 0;
  }
  aside.callout-note { border-left-color: #0969da; }
  aside.callout-tip { border-left-color: #1a7f37; }
  aside.callout-important { border-left-color: #8250df; }
  aside.callout-warning { border-left-color: #9a6700; }
  aside.callout-caution { border-left-color: #cf222e; }
  .fmd-diagram-wrapper {
    display: flex;
    justify-content: center;
    margin: 1.5em 0;
    overflow-x: auto;
  }
  .fmd-diagram-wrapper svg {
    max-width: 100%;
    height: auto;
  }
}"#;

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::borrow::Cow;
    use std::collections::BTreeSet;

    use crate::ast::{Block, Document, Inline};
    use crate::html::CharsetWordMemo;

    #[test]
    fn footnotes_render_refs_notes_section_and_backrefs() {
        let doc = crate::parse_markdown(
            "Text[^1] and two[^two].\n\n[^1]: First note.\n[^two]: Second with *em*.\n",
        );
        let opts = crate::HtmlOptions::default();
        let html = super::render(&doc, &opts);
        assert_eq!(html.matches("class=\"footnote-ref\"").count(), 2);
        assert!(html.contains("<section class=\"footnotes\">"));
        assert!(html.contains("First note."));
        assert!(html.contains("Second with <em>em</em>."));
        assert_eq!(html.matches("class=\"footnote-backref\"").count(), 2);
        assert!(html.contains("id=\"fn-1\"") && html.contains("id=\"fn-two\""));
        assert!(!html.contains("[^1]"), "literal marker must not survive");
        // Definition content renders exactly once (the section), never in flow.
        assert_eq!(html.matches("<p>First note.</p>").count(), 1);
    }

    #[test]
    fn toc_marker_emits_nav_with_real_anchor_ids() {
        let doc =
            crate::parse_markdown("[[TOC]]\n\n# Alpha\n\ntext\n\n## Beta\n\nmore\n\n# Alpha\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("<nav class=\"toc\">"), "nav emitted: {html}");
        // Three headings in order; collision suffix on the second Alpha.
        assert!(html.contains("href=\"#alpha\""), "first alpha id");
        assert!(html.contains("href=\"#beta\""), "beta id");
        assert!(html.contains("href=\"#alpha-2\""), "collision suffix id");
        // The heading itself carries the same id the TOC links to.
        assert!(html.contains("id=\"alpha-2\""), "collision id on heading");
    }

    #[test]
    fn single_bracket_toc_marker_is_recognized() {
        let doc = crate::parse_markdown("[TOC]\n\n# Alpha\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("<nav class=\"toc\">"), "nav emitted: {html}");
        assert!(html.contains("href=\"#alpha\""), "{html}");
        assert!(
            !html.contains("<p>[TOC]</p>"),
            "single-bracket marker must not remain as a paragraph: {html}"
        );
    }

    #[test]
    fn footnote_cited_only_from_another_note_still_gets_a_list_item() {
        let doc = crate::parse_markdown("See[^1].\n\n[^1]: also[^2]\n[^2]: nested\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("id=\"fn-1\""), "{html}");
        assert!(html.contains("id=\"fn-2\""), "nested note missing: {html}");
        assert!(html.contains("nested"), "nested note body dropped: {html}");
        assert!(html.contains("href=\"#fn-2\""), "{html}");
    }

    #[test]
    fn toc_nav_closes_sibling_items_and_wraps_skipped_levels() {
        let doc = crate::parse_markdown("[[TOC]]\n\n# A\n\n# B\n\n### C\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("<nav class=\"toc\">"), "{html}");
        assert!(
            !html.contains("</a>\n<li>"),
            "same-level items must close the previous <li>: {html}"
        );
        assert!(
            !html.contains("<ul>\n<ul>"),
            "a skipped heading level must not nest <ul> in <ul>: {html}"
        );
        assert!(html.contains("</li>\n<li>"), "sibling close: {html}");
    }

    #[test]
    fn toc_depth_marker_filters_levels() {
        let doc = crate::parse_markdown("[[TOC:1]]\n\n# One\n\n## Two\n\n### Three\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("<nav class=\"toc\">"));
        assert!(html.contains("href=\"#one\""));
        assert!(!html.contains("href=\"#two\""), "depth filter excludes h2");
    }

    #[test]
    fn github_alerts_render_as_callouts_with_typed_bodies() {
        let doc = crate::parse_markdown(
            "> [!NOTE]\n> Useful details.\n\n> [!WARNING]\n> Careful **here**.\n",
        );
        let html = render(&doc, &crate::HtmlOptions::default());
        assert!(html.contains("callout-note"), "{html}");
        assert!(html.contains("callout-warning"), "{html}");
        assert!(html.contains("Useful details."));
        assert!(html.contains("Careful <strong>here</strong>."));
        assert!(html.contains("<p class=\"callout-title\">Note</p>"));
        assert!(!html.contains("[!NOTE]"), "marker consumed");
        assert!(!html.contains("[!WARNING]"), "marker consumed");
    }

    #[test]
    fn unknown_alert_tag_degrades_to_plain_blockquote() {
        let doc = crate::parse_markdown("> [!SURLY]\n> not a tag\n");
        let html = render(&doc, &crate::HtmlOptions::default());
        assert!(html.contains("<blockquote>"));
        assert!(html.contains("[!SURLY]"), "unknown tag stays literal");
        assert!(
            !html.contains("<aside class=\"callout"),
            "no callout markup"
        );
    }

    #[test]
    fn same_line_alert_marker_stays_a_blockquote() {
        let doc = crate::parse_markdown("> [!NOTE] urgent details\n");
        let html = render(&doc, &crate::HtmlOptions::default());
        assert!(html.contains("<blockquote>"), "{html}");
        assert!(
            html.contains("[!NOTE]"),
            "marker stays in the quote: {html}"
        );
        assert!(html.contains("urgent details"), "{html}");
    }

    #[test]
    fn mermaid_flowcharts_and_sequence_render_as_svg() {
        let doc = crate::parse_markdown(
            "```mermaid\ngraph TD\n    A[Client] --> B[Server]\n```\n\n```sequence\nsequenceDiagram\n    A->>B: Ping\n    B-->>A: Pong\n```\n",
        );
        let html = render(&doc, &crate::HtmlOptions::default());
        assert!(html.contains("fmd-diagram-wrapper"), "{html}");
        assert!(html.contains("fmd-flowchart"), "{html}");
        assert!(html.contains("Client"));
        assert!(html.contains("Server"));
        assert!(html.contains("fmd-sequence"), "{html}");
        assert!(html.contains("Ping"));
        assert!(html.contains("Pong"));
    }

    #[test]
    fn toc_absent_without_marker() {
        let doc = crate::parse_markdown("# Just a heading\n\nbody\n");
        let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
        assert!(!html.contains("nav class=\"toc\""), "no nav without marker");
        // Heading ids still assigned for anchors.
        assert!(html.contains("id=\"just-a-heading\""));
    }

    #[test]
    fn footnote_ref_without_definition_stays_literal() {
        let doc = crate::parse_markdown("dangling[^nope] here\n");
        let html = super::render(&doc, &crate::HtmlOptions::default());
        assert!(html.contains("[^nope]"), "unmatched refs stay literal");
        assert!(
            !html.contains("<section class=\"footnotes\">"),
            "no section without definitions"
        );
    }

    use crate::highlight::{Span, Tok};
    use crate::{HtmlOptions, PdfImageAsset};

    use super::{
        FontCharSet, HTML_FONT_SEED, MATH_CACHE_MAX_ENTRIES, RenderState, UrlContext,
        ascii_char_mask, ascii_char_masks, base64_encode, css_num, css_token,
        css_without_remote_imports, emit_highlighted_spans, escape_attr, escape_text,
        find_ascii_case_insensitive, html_image_asset_mime, initial_body_capacity,
        inlines_to_plain, push_escaped_attr, push_html_image_asset_data_uri, push_u64, render,
        safe_url, sanitize_custom_css, slug, slug_inlines, svg_without_remote_style_imports,
    };

    #[test]
    fn css_num_folds_non_finite_to_zero() {
        // NaN/inf would otherwise serialize to invalid CSS tokens.
        assert_eq!(css_num(f32::NAN), "0");
        assert_eq!(css_num(f32::INFINITY), "0");
        assert_eq!(css_num(f32::NEG_INFINITY), "0");
        // Finite values are unaffected.
        assert_eq!(css_num(1.5), "1.5");
        assert_eq!(css_num(0.0), "0");
    }

    #[test]
    fn css_token_filters_to_safe_css_value_bytes() {
        assert_eq!(css_token("#123 abc/def(50%)"), "#123 abc/def(50%)");
        assert_eq!(
            css_token("url(javascript:alert(1))"),
            "url(javascriptalert(1))"
        );
        assert_eq!(css_token("\n\t;"), "initial");
    }

    #[test]
    fn repeated_supported_code_blocks_reuse_non_consecutive_highlight_html() {
        let mut state = RenderState::default();
        let rust = "fn main() { println!(\"hi\"); }\n";
        let python = "print('hi')\n";

        let mut first_rust = String::new();
        state.highlight_code("rust", rust, &mut first_rust);
        assert!(!state.highlight_spans.is_empty());

        let mut first_python = String::new();
        state.highlight_code("python", python, &mut first_python);

        let mut second_rust = String::new();
        state.highlight_code("rust", rust, &mut second_rust);

        assert_eq!(second_rust, first_rust);
        assert_eq!(state.highlight_cache.len(), 2);
        assert!(
            state
                .highlight_cache
                .iter()
                .any(|entry| entry.lang == "rust"
                    && entry.code == rust
                    && entry.rendered_html == first_rust)
        );
        assert!(
            state
                .highlight_cache
                .iter()
                .any(|entry| entry.lang == "python"
                    && entry.code == python
                    && entry.rendered_html == first_python)
        );
    }

    #[test]
    fn unknown_code_blocks_emit_plain_text_without_cache_entry() {
        let mut state = RenderState::default();
        let rust = "fn main() {}\n";
        let unknown = "1 < 2 && 3\n";

        let mut rust_out = String::new();
        state.highlight_code("rust", rust, &mut rust_out);
        assert_eq!(state.highlight_cache.len(), 1);
        assert!(!state.highlight_spans.is_empty());

        let mut unknown_out = String::new();
        state.highlight_code("not-a-language", unknown, &mut unknown_out);

        assert_eq!(unknown_out, "1 &lt; 2 &amp;&amp; 3\n");
        assert_eq!(
            state.highlight_cache.len(),
            1,
            "unsupported languages must not evict supported highlight entries"
        );
        assert!(
            state
                .highlight_cache
                .iter()
                .any(|entry| entry.lang == "rust" && entry.code == rust)
        );
        assert!(
            state.highlight_spans.is_empty(),
            "unsupported languages should leave no stale reusable spans"
        );
    }

    #[test]
    fn url_cache_memoizes_safe_and_rejected_destinations_by_context() {
        let mut state = RenderState::default();
        let link = " https://example.com/path?a=1 ";
        let unsafe_link = "java script:alert(1)";
        let mailto = "mailto:team@example.com";

        assert_eq!(
            state.safe_url_cached(link, UrlContext::Link),
            Some("https://example.com/path?a=1")
        );
        assert_eq!(state.url_cache.len(), 1);
        assert_eq!(
            state.safe_url_cached(link, UrlContext::Link),
            Some("https://example.com/path?a=1")
        );
        assert_eq!(
            state.url_cache.len(),
            1,
            "repeated safe URLs should reuse the cached decision"
        );

        assert_eq!(state.safe_url_cached(unsafe_link, UrlContext::Link), None);
        assert_eq!(state.url_cache.len(), 2);
        assert_eq!(state.safe_url_cached(unsafe_link, UrlContext::Link), None);
        assert_eq!(
            state.url_cache.len(),
            2,
            "repeated rejected URLs should reuse the cached decision"
        );

        assert_eq!(
            state.safe_url_cached(mailto, UrlContext::Link),
            Some(mailto)
        );
        assert_eq!(state.safe_url_cached(mailto, UrlContext::Image), None);
        assert_eq!(
            state.url_cache.len(),
            4,
            "the same raw URL has distinct safety decisions by render context"
        );
    }

    #[test]
    fn url_cache_hit_re_slices_the_exact_safe_url_trim_range() {
        // Hits must return the same bytes as the miss path without re-running
        // safe_url. The trim class includes multi-byte control chars (e.g. U+0085
        // NEL, 2 bytes), so the cached byte range must come from the slice
        // safe_url itself returned, never from a byte-wise re-trim.
        let cases: &[(&str, UrlContext)] = &[
            (
                "\u{85} https://example.com/path?q=1\u{85} ",
                UrlContext::Link,
            ),
            ("\t\u{9c}relative/doc.md\u{7f}\n", UrlContext::Link),
            ("mailto:team@example.com\u{a0}", UrlContext::Link),
            ("#fragment-only", UrlContext::Link),
            ("", UrlContext::Link),
            ("   ", UrlContext::Link),
            ("  https://imgs.example.com/a.png  ", UrlContext::Image),
            ("", UrlContext::Image),
            (" \u{85} ", UrlContext::Image),
            ("  javascript:alert(1)  ", UrlContext::Link),
            ("  data:image/png;base64,AAAA  ", UrlContext::Image),
        ];
        for &(url, context) in cases {
            let mut state = RenderState::default();
            let expected = safe_url(url, context);
            assert_eq!(
                state.safe_url_cached(url, context),
                expected,
                "miss must return safe_url verbatim for {url:?}"
            );
            assert_eq!(
                state.safe_url_cached(url, context),
                expected,
                "hit must re-slice to the identical bytes for {url:?}"
            );
            assert_eq!(
                state.safe_url_cached(url, context),
                expected,
                "third lookup stays byte-stable for {url:?}"
            );
        }
    }

    #[test]
    fn math_cache_memoizes_formulas_by_trimmed_source_and_display() {
        let mut state = RenderState::default();
        let raw = "  \\frac{a}{b} + c^2  ";
        let mut inline_out = String::new();
        assert!(
            state.push_mathml_cached(raw, false, &mut inline_out),
            "parsable formula must push MathML"
        );
        assert_eq!(state.math_cache.len(), 1);

        // Same formula with different surrounding whitespace: identical
        // trimmed key, so still one entry and byte-identical output.
        let mut hit_out = String::new();
        assert!(state.push_mathml_cached("\\frac{a}{b} + c^2", false, &mut hit_out));
        assert_eq!(
            state.math_cache.len(),
            1,
            "trimmed-equal formulas share one cache entry"
        );
        assert_eq!(hit_out, inline_out);

        // The display flag is part of the key: a separate entry whose MathML
        // differs from the inline form.
        let mut display_out = String::new();
        assert!(state.push_mathml_cached(raw, true, &mut display_out));
        assert_eq!(state.math_cache.len(), 2);
        assert_ne!(display_out, inline_out);

        // Hit bytes equal a fresh uncached parse+render of the same formula.
        let node = fmd_math::parse(raw.trim()).unwrap();
        let mut fresh = String::new();
        fresh.push_str(&fmd_math::to_mathml(&node, false));
        assert_eq!(inline_out, fresh);

        // Unparseable sources push no MathML and are not cached.
        let mut bad_out = String::new();
        assert!(!state.push_mathml_cached("{x \\right) y}", false, &mut bad_out));
        assert!(bad_out.is_empty());
        assert_eq!(
            state.math_cache.len(),
            2,
            "parse failures must not evict or add cache entries"
        );
    }

    #[test]
    fn math_cache_caps_at_bound_and_repeated_formulas_render_deterministically() {
        let mut state = RenderState::default();
        let mut out = String::new();
        for i in 0..(MATH_CACHE_MAX_ENTRIES + 8) {
            let tex = format!("x^{i} + y_{i}");
            assert!(state.push_mathml_cached(&tex, i % 2 == 0, &mut out));
        }
        assert_eq!(
            state.math_cache.len(),
            MATH_CACHE_MAX_ENTRIES,
            "ring eviction must cap the cache at the bound"
        );

        // End-to-end: the same formula repeated across paragraphs, inline
        // display math, and a math block renders byte-identically on every
        // pass (determinism doctrine), exercising miss and hit paths alike.
        let src = "Intro $E = mc^2$ here.\n\nBody repeats $E = mc^2$ plus $$\\int_0^1 x\\,dx$$.\n\n$$E = mc^2$$\n";
        let doc = crate::parse_markdown(src);
        let opts = crate::HtmlOptions::default();
        let first = super::render(&doc, &opts);
        let second = super::render(&doc, &opts);
        assert_eq!(first, second);
        assert!(
            first.contains("<math"),
            "math-heavy input must emit MathML, got: {first}"
        );
    }

    #[test]
    fn every_highlighted_token_kind_is_escaped() {
        // The HTML lexer reports `<?x>...?>` as a single keyword; a keyword
        // carrying markup must still come out as text, never as tags.
        let code = "<?x><img src=x onerror=alert(1)>?>";
        for kind in [Tok::Keyword, Tok::Type, Tok::Func, Tok::Number] {
            let span = [Span {
                kind,
                start: 0,
                end: code.len(),
            }];
            let mut out = String::new();
            emit_highlighted_spans(code, &mut out, &span);
            assert!(!out.contains("<img"), "{kind:?}: {out}");
            assert!(
                out.contains("&lt;img src=x onerror=alert(1)&gt;"),
                "{kind:?}: {out}"
            );
        }

        let code = "fn < &";
        let spans = [
            Span {
                kind: Tok::Keyword,
                start: 0,
                end: 2,
            },
            Span {
                kind: Tok::Plain,
                start: 2,
                end: 3,
            },
            Span {
                kind: Tok::Operator,
                start: 3,
                end: 4,
            },
            Span {
                kind: Tok::Plain,
                start: 4,
                end: 5,
            },
            Span {
                kind: Tok::Punct,
                start: 5,
                end: 6,
            },
        ];
        let mut out = String::new();
        emit_highlighted_spans(code, &mut out, &spans);

        assert_eq!(
            out,
            "<span class=\"tok-kw\">fn</span> <span class=\"tok-op\">&lt;</span> <span class=\"tok-pn\">&amp;</span>"
        );
    }

    #[test]
    fn font_char_set_keeps_btree_character_order() {
        let mut fast = FontCharSet::default();
        let mut btree = BTreeSet::new();
        for ch in ['é', 'A', '\n', '•', 'z', '\0', ' ', '—', 'A'] {
            fast.insert(ch);
            btree.insert(ch);
        }
        let mut memo = CharsetWordMemo::default();
        fast.extend_text("ba\t", &mut memo);
        btree.extend("ba\t".chars());

        let expected: Vec<char> = btree.into_iter().collect();
        assert_eq!(fast.to_chars(), expected);
    }

    #[test]
    fn font_char_set_extend_text_matches_per_char_reference() {
        let mut memo = CharsetWordMemo::default();
        for text in [
            "",
            "Plain ASCII text 123 !?",
            "\0\t\n ASCII controls and punctuation",
            "é",
            "ASCII prefix then Café — and emoji \u{1F600}",
            "Unicode first Ω then ASCII tail",
            "长 ASCII 与 CJK 交替 tail resumes bulk after every char",
            "word-boundary straé ddle: multibyte at an 8-byte seam",
            HTML_FONT_SEED,
        ] {
            let mut fast = FontCharSet::default();
            let mut reference = FontCharSet::default();

            fast.extend_text(text, &mut memo);
            reference.extend_text_slow_reference(text);

            assert_eq!(fast.ascii_mask, reference.ascii_mask, "text {text:?}");
            assert_eq!(fast.non_ascii, reference.non_ascii, "text {text:?}");
            assert_eq!(fast.to_chars(), reference.to_chars(), "text {text:?}");
        }
    }

    #[test]
    fn font_char_set_extend_text_accumulates_and_survives_memo_collisions() {
        // One shared memo across many runs: repeated runs must hit the memo,
        // and >4096 distinct words must force direct-mapped collisions —
        // both must stay invisible in the accumulated charset.
        let mut fast = FontCharSet::default();
        let mut reference = FontCharSet::default();
        let mut memo = CharsetWordMemo::default();
        let mut stream: Vec<String> = Vec::new();
        for i in 0..6000u32 {
            stream.push(format!("{i:08} padded run {i:06}x"));
        }
        // Repeat earlier runs so memo hits dominate some passes.
        for i in 0..500u32 {
            stream.push(format!("{i:08} padded run {i:06}x"));
        }
        stream.push("tail with — em dash and “quotes” then more ASCII text".to_string());
        stream.push("长段中文夹 ASCII 内容继续 bulk resume".to_string());
        for text in &stream {
            fast.extend_text(text, &mut memo);
            reference.extend_text_slow_reference(text);
        }
        assert_eq!(fast.ascii_mask, reference.ascii_mask);
        assert_eq!(fast.non_ascii, reference.non_ascii);
        assert_eq!(fast.to_chars(), reference.to_chars());
    }

    #[test]
    fn ascii_char_mask_table_matches_shift_definition() {
        for byte in 0u8..=127 {
            assert_eq!(ascii_char_mask(byte), 1u128 << u32::from(byte));
        }
    }

    #[test]
    fn sanitize_custom_css_neutralizes_style_end_tag() {
        // A stylesheet that tries to close the <style> element and inject markup
        // must not survive as a live HTML end tag.
        let css = "body{color:red}</style><script>alert(1)</script>";
        let out = sanitize_custom_css(css);
        // No `</style` end tag survives to close the raw-text element early.
        assert!(!out.to_ascii_lowercase().contains("</style"));
        // The break-out `</style` became `<\/style` — CSS-harmless (\/ == /).
        assert!(out.contains("<\\/style>"));
        // Non-style markup is left as inert raw-text CSS content, unchanged.
        assert!(out.contains("<script>alert(1)</script>"));
        assert!(out.starts_with("body{color:red}"));
    }

    #[test]
    fn sanitize_custom_css_preserves_case_and_passes_clean_css() {
        assert_eq!(sanitize_custom_css("p{margin:0}"), "p{margin:0}");
        // Mixed-case end tag is still neutralized, original casing preserved.
        let out = sanitize_custom_css("</STYLE>");
        assert_eq!(out, "<\\/STYLE>");
    }

    #[test]
    fn base64_encoder_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff]), "/w==");
        assert_eq!(base64_encode(&[0x00, 0xff]), "AP8=");
        assert_eq!(
            base64_encode(&[0x00, 0x01, 0x02, 0x03, 0x04, 0x05]),
            "AAECAwQF"
        );
        assert_eq!(
            base64_encode(&[0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa]),
            "/+7dzLuq"
        );
    }

    #[test]
    fn svg_asset_data_uri_strips_remote_style_imports() {
        let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>@import url('https://fonts.googleapis.com/css2?family=Inter');
.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let clean = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let opts = HtmlOptions {
            image_assets: vec![PdfImageAsset::new("diagram.svg", dirty.as_slice())],
            ..HtmlOptions::default()
        };
        let mut out = String::new();

        assert!(push_html_image_asset_data_uri(
            "diagram.svg",
            &opts,
            &mut out
        ));
        assert_eq!(
            out,
            format!(
                "data:image/svg+xml;base64,{}",
                base64_encode(clean.as_slice())
            )
        );
    }

    #[test]
    fn svg_asset_data_uri_accepts_case_insensitive_xml_and_svg_tags() {
        let svg = br#"<?XML version="1.0" encoding="UTF-8"?>
<SVG xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
<rect width="10" height="10"/></SVG>"#;
        let opts = HtmlOptions {
            image_assets: vec![PdfImageAsset::new("diagram.svg", svg.as_slice())],
            ..HtmlOptions::default()
        };
        let mut out = String::new();

        assert!(push_html_image_asset_data_uri(
            "diagram.svg",
            &opts,
            &mut out
        ));
        assert_eq!(
            out,
            format!(
                "data:image/svg+xml;base64,{}",
                base64_encode(svg.as_slice())
            )
        );
    }

    #[test]
    fn svg_asset_data_uri_strips_remote_imports_with_semicolon_rich_urls() {
        let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>@import url('https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&amp;display=swap');
.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let clean = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let opts = HtmlOptions {
            image_assets: vec![PdfImageAsset::new("diagram.svg", dirty.as_slice())],
            ..HtmlOptions::default()
        };
        let mut out = String::new();

        assert!(push_html_image_asset_data_uri(
            "diagram.svg",
            &opts,
            &mut out
        ));
        assert_eq!(
            out,
            format!(
                "data:image/svg+xml;base64,{}",
                base64_encode(clean.as_slice())
            )
        );
    }

    #[test]
    fn svg_asset_data_uri_strips_protocol_relative_remote_style_imports() {
        let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>@import url(//cdn.example.test/fmd.css);
@import "//fonts.example.test/fmd.css";
@IMPORT /* remote */ URL("//cdn.example.test/upper.css");
.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let clean = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let opts = HtmlOptions {
            image_assets: vec![PdfImageAsset::new("diagram.svg", dirty.as_slice())],
            ..HtmlOptions::default()
        };
        let mut out = String::new();

        assert!(push_html_image_asset_data_uri(
            "diagram.svg",
            &opts,
            &mut out
        ));
        assert_eq!(
            out,
            format!(
                "data:image/svg+xml;base64,{}",
                base64_encode(clean.as_slice())
            )
        );
    }

    #[test]
    fn svg_asset_data_uri_strips_remote_import_at_style_eof_without_semicolon() {
        let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>@import url('https://fonts.example.test/fmd.css')</style>
<style>.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let clean = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style></style>
<style>.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;
        let opts = HtmlOptions {
            image_assets: vec![PdfImageAsset::new("diagram.svg", dirty.as_slice())],
            ..HtmlOptions::default()
        };
        let mut out = String::new();

        assert!(push_html_image_asset_data_uri(
            "diagram.svg",
            &opts,
            &mut out
        ));
        assert_eq!(
            out,
            format!(
                "data:image/svg+xml;base64,{}",
                base64_encode(clean.as_slice())
            )
        );
    }

    #[test]
    fn checked_in_showcase_svg_drops_google_fonts_import_without_residue() {
        let clean =
            svg_without_remote_style_imports(include_bytes!("../examples/showcase-mermaid.svg"));
        assert!(
            std::str::from_utf8(clean.as_ref()).is_ok(),
            "showcase SVG should stay UTF-8"
        );
        let clean_text = String::from_utf8_lossy(clean.as_ref());

        assert!(!clean_text.contains("@import"));
        assert!(!clean_text.contains("fonts.googleapis"));
        assert!(!clean_text.contains("500;600;700"));
        assert!(clean_text.contains(".fm-text"));
        assert!(matches!(clean, Cow::Owned(_)));
    }

    #[test]
    fn svg_asset_data_uri_leaves_non_remote_imports_unchanged() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>@import url('diagram.css');
@import url('/assets//diagram.css');
.node{fill:#123456}</style>
<rect class="node" width="10" height="10"/></svg>"#;

        assert!(matches!(
            svg_without_remote_style_imports(svg),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn svg_asset_data_uri_does_not_strip_import_text_inside_css_strings() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg">
<style>.node::before{content:"@import url('https://example.com/not-a-rule.css');"}</style>
<rect class="node" width="10" height="10"/></svg>"#;

        assert!(matches!(
            svg_without_remote_style_imports(svg),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn push_u64_writes_decimal_without_padding() {
        let mut out = String::new();
        push_u64(&mut out, 0);
        out.push(',');
        push_u64(&mut out, 42);
        out.push(',');
        push_u64(&mut out, u64::MAX);

        assert_eq!(out, "0,42,18446744073709551615");
    }

    #[test]
    fn escape_text_and_attr_borrow_clean_inputs() {
        assert!(matches!(
            escape_text("plain quoted \" text"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(escape_attr("plain-path_123"), Cow::Borrowed(_)));

        assert_eq!(escape_text("a < b & c").as_ref(), "a &lt; b &amp; c");
        assert!(matches!(escape_text("a < b"), Cow::Owned(_)));
        let mut attr = String::from("prefix:");
        push_escaped_attr("say \"hi\" & go", &mut attr);
        assert_eq!(attr, "prefix:say &quot;hi&quot; &amp; go");
        assert_eq!(
            escape_attr("say \"hi\" & go").as_ref(),
            &attr["prefix:".len()..]
        );
        assert!(matches!(escape_attr("say \"hi\""), Cow::Owned(_)));
    }

    #[test]
    fn initial_body_capacity_scales_with_a_cap() {
        assert_eq!(initial_body_capacity(0), 0);
        assert_eq!(initial_body_capacity(8), 32_768);
        assert_eq!(initial_body_capacity(usize::MAX), 4 * 1024 * 1024);
    }

    #[test]
    fn render_writes_body_between_document_envelope() {
        let doc = Document {
            blocks: vec![
                Block::Heading {
                    level: 1,
                    inlines: vec![Inline::Text("Title".to_string())],
                },
                Block::Paragraph(vec![Inline::Text("A < B".to_string())]),
            ],
        };
        let opts = HtmlOptions {
            title: Some("Pinned".to_string()),
            custom_css: Some("p{margin:0}".to_string()),
            ..HtmlOptions::default()
        };

        let html = render(&doc, &opts);

        assert_eq!(
            html,
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>Pinned</title>\n<style>\np{margin:0}</style>\n</head>\n<body>\n\
<main class=\"fmd\">\n<h1 id=\"title\">Title</h1>\n<p>A &lt; B</p>\n\
</main>\n</body>\n</html>\n"
        );
    }

    #[test]
    fn heading_writer_preserves_public_ast_decimal_level() {
        let doc = Document {
            blocks: vec![Block::Heading {
                level: 12,
                inlines: vec![Inline::Text(String::from("Odd Level"))],
            }],
        };
        let html = super::render(&doc, &HtmlOptions::default());

        assert!(html.contains("<h12 id=\"odd-level\">Odd Level</h12>"));
    }

    const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

    #[test]
    fn image_asset_mime_uses_content_and_requires_an_actual_svg_root() {
        assert_eq!(html_image_asset_mime(PNG_MAGIC), Some("image/png"));
        assert_eq!(
            html_image_asset_mime(b"\xff\xd8\xff\xe0"),
            Some("image/jpeg")
        );
        for version in [b"GIF87a", b"GIF89a"] {
            assert_eq!(html_image_asset_mime(version), Some("image/gif"));
        }
        for svg in [
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
            "\u{feff}  <?xml version='1.0'?>\n<!-- exported logo --><svg/>",
            "<?xml version='1.0'?><!DOCTYPE svg PUBLIC 'svg > public' 'svg.dtd'><svg/>",
            "<!DOCTYPE svg [<!ENTITY label 'a > b'>]><svg/>",
        ] {
            assert_eq!(
                html_image_asset_mime(svg.as_bytes()),
                Some("image/svg+xml"),
                "{svg}"
            );
        }
        for unsupported in [
            "not an image",
            "GIF88a",
            "gif89a",
            "<html><body>not SVG</body></html>",
            "<?xml version='1.0'?><html><svg/></html>",
            "<?xml version='1.0'?><rect/>",
            "<svgscript/>",
            "<svg",
            "<!-- <svg/> -->",
            "<!-- never closed <svg/>",
            "<?xml never closed <svg/>",
            "<!DOCTYPE svg [ never closed <svg/>",
        ] {
            assert_eq!(
                html_image_asset_mime(unsupported.as_bytes()),
                None,
                "{unsupported}"
            );
        }
        assert_eq!(html_image_asset_mime(b"\xff\xfe"), None);
    }

    #[test]
    fn png_asset_renders_as_data_uri_and_unmatched_asset_falls_back_to_url() {
        let doc = Document {
            blocks: vec![Block::Paragraph(vec![
                Inline::Image {
                    dest: "chart.png".to_string(),
                    title: None,
                    alt: "Chart".to_string(),
                },
                Inline::Image {
                    dest: "missing.png".to_string(),
                    title: None,
                    alt: "Other".to_string(),
                },
            ])],
        };
        let opts = HtmlOptions {
            image_assets: vec![
                // A non-matching asset first, so lookup iterates past it.
                PdfImageAsset::new("decoy.svg", b"<svg/>".as_slice()),
                PdfImageAsset::new("chart.png", PNG_MAGIC),
            ],
            ..HtmlOptions::default()
        };

        let html = render(&doc, &opts);

        assert!(
            html.contains("<img src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"Chart\">"),
            "matched PNG asset must inline as a data URI: {html}"
        );
        assert!(
            html.contains("<img src=\"missing.png\" alt=\"Other\">"),
            "unmatched destination must keep the original URL: {html}"
        );
    }

    #[test]
    fn svg_stripper_returns_borrowed_for_non_utf8_or_no_remote_url_inputs() {
        // Invalid UTF-8 is passed through untouched.
        assert!(matches!(
            svg_without_remote_style_imports(b"\xff\xfe@import http://x"),
            Cow::Borrowed(_)
        ));
        // An @import with no remote URL anywhere in the SVG returns early.
        assert!(matches!(
            svg_without_remote_style_imports(b"<svg><style>@import url('x.css');</style></svg>"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn svg_stripper_detects_https_only_remote_imports() {
        // No plain `http://` anywhere (the xmlns is https too): the https probe
        // alone must trigger the strip.
        let dirty = b"<svg xmlns=\"https://www.w3.org/2000/svg\">\
<style>@import url('https://fonts.example/css');.a{fill:#123}</style></svg>";
        let clean =
            String::from_utf8_lossy(svg_without_remote_style_imports(dirty).as_ref()).into_owned();
        assert!(!clean.contains("@import"), "{clean}");
        assert!(!clean.contains("fonts.example"), "{clean}");
        assert!(clean.contains(".a{fill:#123}"), "{clean}");
    }

    #[test]
    fn svg_stripper_stops_at_unclosed_style_tags() {
        // `<style` with no `>` at all.
        assert!(matches!(
            svg_without_remote_style_imports(b"<svg d='@import http://x'><style"),
            Cow::Borrowed(_)
        ));
        // `<style>` opened but never closed with `</style`.
        assert!(matches!(
            svg_without_remote_style_imports(b"<svg d='@import http://x'><style>.a{}"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn css_import_stripping_handles_comments_quotes_parens_and_boundaries() {
        // A comment inside the @import statement is scanned through (including a
        // lone '*' that does not close it).
        assert_eq!(
            css_without_remote_imports("@import /* a*b */ url(http://x);rest").as_deref(),
            Some("rest")
        );
        // A backslash-escaped quote inside the URL string does not end it.
        assert_eq!(
            css_without_remote_imports("@import \"a\\\"b http://x\";p{}").as_deref(),
            Some("p{}")
        );
        // A ';' inside url(...) parens does not terminate the statement.
        assert_eq!(
            css_without_remote_imports("@import url(http://x;y);tail").as_deref(),
            Some("tail")
        );
        // Style-block EOF is a valid at-rule boundary, even without ';'.
        assert_eq!(
            css_without_remote_imports("@import url(http://x)").as_deref(),
            Some("")
        );
        // A structurally incomplete url(...) is still left untouched.
        assert_eq!(css_without_remote_imports("@import url(http://x"), None);
        // A trailing backslash inside a quoted URL cannot escape past EOF.
        assert_eq!(css_without_remote_imports("@import \"http://x\\"), None);
        // `*X` (not `*/`) before @import is no comment end; `*/` with no
        // matching `/*` earlier is not a comment either — neither is a rule
        // boundary, so both stay untouched.
        assert_eq!(css_without_remote_imports("**@import url(http://x);"), None);
        assert_eq!(css_without_remote_imports("*/@import url(http://x);"), None);
        // At-rule boundary holds across a preceding comment...
        assert_eq!(
            css_without_remote_imports("p{}/* note */@import url(http://x);").as_deref(),
            Some("p{}/* note */")
        );
        // ...but a non-boundary "@import" (mid-declaration) is not a rule.
        assert_eq!(css_without_remote_imports("a@import url(http://x);"), None);
        // A local import is preserved while the remote one after it is dropped.
        assert_eq!(
            css_without_remote_imports("@import url(local.css);@import url(http://r);x").as_deref(),
            Some("@import url(local.css);x")
        );
    }

    #[test]
    fn find_ascii_case_insensitive_empty_needle_matches_at_start() {
        assert_eq!(find_ascii_case_insensitive("abc", ""), Some(0));
        assert_eq!(find_ascii_case_insensitive("", ""), Some(0));
        assert_eq!(find_ascii_case_insensitive("aBc", "bC"), Some(1));
    }

    #[test]
    fn ascii_char_masks_builder_sets_exactly_one_bit_per_ascii_index() {
        let masks = ascii_char_masks();
        for (idx, mask) in masks.iter().enumerate() {
            if idx < 128 {
                assert_eq!(*mask, 1u128 << idx, "mask for ASCII {idx}");
            } else {
                assert_eq!(*mask, 0, "non-ASCII index {idx} must stay empty");
            }
        }
    }

    #[test]
    fn slug_collapses_separator_runs_in_one_pass() {
        let mut heading = String::from("---Alpha");
        heading.push_str(&" _-".repeat(4096));
        heading.push_str("Beta---");

        assert_eq!(slug(&heading), "alpha-beta");
    }

    #[test]
    fn slug_inlines_matches_plain_text_slug_semantics() {
        let inlines = vec![
            Inline::Text(String::from("Alpha")),
            Inline::SoftBreak,
            Inline::Strong(vec![Inline::Text(String::from("Beta_Gamma"))]),
            Inline::HardBreak,
            Inline::Link {
                dest: String::from("https://example.com"),
                title: None,
                content: vec![Inline::Code(String::from("Delta-Value"))],
            },
            Inline::Image {
                dest: String::from("image.png"),
                title: Some(String::from("ignored")),
                alt: String::from("Echo"),
            },
            Inline::Html(String::from("<Raw>")),
        ];

        assert_eq!(slug_inlines(&inlines), slug(&inlines_to_plain(&inlines)));
    }
}

#[cfg(test)]
mod highlight_budget_tests {
    use super::*;

    #[test]
    fn huge_fences_do_not_retain_source_html_or_span_copies() {
        let mut state = RenderState::default();
        let code = "let value = call(42);\n".repeat(8192);
        let mut actual = String::new();
        state.highlight_code("rust", &code, &mut actual);
        let mut expected = String::new();
        emit_highlighted_spans(
            &code,
            &mut expected,
            &crate::highlight::highlight("rust", &code),
        );
        assert_eq!(actual, expected);
        assert!(state.highlight_cache.is_empty());
        assert_eq!(state.highlight_spans.capacity(), 0);
    }

    #[test]
    fn dense_small_fences_cannot_fill_the_cache_with_expanded_html() {
        let mut state = RenderState::default();
        // The source fits admission, but its individual punctuation tokens
        // expand well beyond the per-entry HTML budget.
        let code = "();".repeat(4096);
        let mut actual = String::new();
        state.highlight_code("rust", &code, &mut actual);
        assert!(actual.len() > HIGHLIGHT_CACHE_MAX_HTML_BYTES);
        assert!(state.highlight_cache.is_empty());
        assert!(
            state.highlight_spans.capacity()
                <= HIGHLIGHT_SPANS_MAX_RETAINED_BYTES / std::mem::size_of::<Span>()
        );
        state.highlight_code("rust", "let small = 1;", &mut actual);
        assert_eq!(
            state.highlight_cache.len(),
            1,
            "small repeated fences still benefit from caching"
        );
    }
}
