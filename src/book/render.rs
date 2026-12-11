//! Reusable, host-independent book rendering from one parsed book.

#[cfg(test)]
use crate::Inline;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
use super::build_book;
use super::{
    Book, BookInput, BookParseOptions, BookSourceDiagnostics,
    build_book_with_diagnostics_and_options, inject_book_nav, merge, out_name, paths,
};
use crate::wasm::WasmRenderOptions;
use crate::{
    Block, Document, HtmlOptions, PdfImageAsset, PdfOptions, RenderError, Result, ZipWriter,
    render_html_document,
};

#[path = "chapter_preview.rs"]
mod chapter_preview;
#[path = "pdf_links.rs"]
mod pdf_links;
#[path = "verification.rs"]
mod verification;
pub(crate) use pdf_links::document::{
    audit as audit_document_note_links, render as render_document_note_links,
};
#[cfg(feature = "cli")]
pub(crate) use verification::verify_book_pdf;
pub use verification::{BookPdfDestination, BookPdfVerificationReport};
#[path = "site_publication.rs"]
mod site_publication;
#[path = "site_search.rs"]
pub(crate) mod site_search;
#[path = "source_bundle.rs"]
mod source_bundle;

const MAX_CHAPTERS: usize = 4096;
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: usize = 128 * 1024 * 1024;
const MAX_IMAGES: usize = 4096;
const MAX_SITE_BYTES: usize = 256 * 1024 * 1024;

/// A chapter-aware PDF and the fidelity findings from that exact emission.
///
/// Source warnings describe rendered content after profile selection, chapter
/// asset resolution and footnote preparation. Pagination warnings use the final
/// writer result, including fitting and generated contents pages. No second
/// layout is run to predict whether the emitted PDF needed a fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookPdfRenderReport {
    pub bytes: Vec<u8>,
    pub pagination: crate::PdfPaginationReport,
    pub warnings: Vec<crate::RenderWarning>,
}

/// Parse once, then render PDF, EPUB, or a complete HTML-site ZIP repeatedly.
/// Assets are supplied as bytes, keyed by book-relative source paths. No
/// filesystem, network, environment, or native runtime is accessed.
///
/// Render options can change without reparsing source documents. Select the
/// source dialect with [`Self::new_with_profile`] or
/// [`Self::from_sources_with_profile`]. Later `options_mut().profile` changes
/// apply only the AST compatibility transform; use [`super::BookWorkspace`]
/// to change source dialects without losing original inline syntax. Each render
/// validates asset budgets; `options_mut` cannot bypass those checks.
#[derive(Debug, Clone)]
pub struct BookRenderer {
    book: Book,
    source_diagnostics: BookSourceDiagnostics,
    options: WasmRenderOptions,
    parse_options: BookParseOptions,
    source_length: usize,
}

impl BookRenderer {
    /// Build a reusable renderer. Input order is the reading order.
    ///
    /// # Errors
    /// Rejects invalid book paths, collisions, more than 4096 chapters, or
    /// more than 64 MiB of source text and logical path bytes before parsing.
    pub fn new(inputs: &[BookInput]) -> Result<Self> {
        Self::new_with_profile(inputs, None)
    }

    /// Parse source and diagnostics under an explicit authoring profile once.
    /// The selected profile also configures every subsequent publication.
    /// Source strings are not retained; use a `BookWorkspace` to switch dialects.
    ///
    /// # Errors
    /// Same bounded source/path/diagnostic admission as [`Self::new`].
    pub fn new_with_profile(inputs: &[BookInput], profile: Option<crate::Profile>) -> Result<Self> {
        Self::new_with_options(
            inputs,
            BookParseOptions {
                profile,
                smart_punctuation: false,
            },
        )
    }

    /// Parse once using source-aware dialect and typography choices.
    /// All publications share the resulting titles, anchors and destinations.
    ///
    /// # Errors
    /// Same bounded admission as [`Self::new`].
    pub fn new_with_options(inputs: &[BookInput], parse_options: BookParseOptions) -> Result<Self> {
        if inputs.is_empty() || inputs.len() > MAX_CHAPTERS {
            return Err(invalid("expected between 1 and 4096 chapters"));
        }
        let mut source_length = 0usize;
        let mut total = 0usize;
        for input in inputs {
            source_length = source_length
                .checked_add(input.source.len())
                .ok_or_else(|| invalid("source size overflow"))?;
            for len in [input.source.len(), input.path.len()] {
                total = total
                    .checked_add(len)
                    .ok_or_else(|| invalid("source size overflow"))?;
                if total > MAX_SOURCE_BYTES {
                    return Err(invalid("source text and paths exceed the 64 MiB limit"));
                }
            }
        }
        let (book, source_diagnostics) =
            build_book_with_diagnostics_and_options(inputs, parse_options)?;
        Ok(Self {
            book,
            source_diagnostics,
            options: WasmRenderOptions {
                profile: parse_options.profile,
                smart_punctuation: parse_options.smart_punctuation,
                ..WasmRenderOptions::default()
            },
            source_length,
            parse_options,
        })
    }

    /// The parsed, immutable book model.
    #[must_use]
    pub fn book(&self) -> &Book {
        &self.book
    }

    /// Complete parser findings from the same chapter capture as the retained
    /// AST. Reading this report never reparses source or loads host resources.
    /// Diagnostic ranges retain expanded/rebased chapter coordinates; the
    /// additive source-location sidecar names verified original source ranges.
    #[must_use]
    pub fn source_diagnostics(&self) -> &BookSourceDiagnostics {
        &self.source_diagnostics
    }

    /// Original Markdown byte count, excluding logical filenames.
    /// Includes separately supplied resources when built with `from_sources`.
    #[must_use]
    pub fn source_length(&self) -> usize {
        self.source_length
    }

    /// Actual source choices used for the retained AST, independent of later
    /// presentation-option changes. Source text is retained by `BookWorkspace`.
    #[must_use]
    pub const fn parse_options(&self) -> BookParseOptions {
        self.parse_options
    }

    pub(crate) fn set_equivalent_parse_options(&mut self, options: BookParseOptions) {
        self.parse_options = options;
        self.options.profile = options.profile;
        self.options.smart_punctuation = options.smart_punctuation;
    }

    pub(crate) fn validate_source_options(&self) -> Result<()> {
        if self.options.smart_punctuation != self.parse_options.smart_punctuation {
            return Err(invalid(
                "smart punctuation requires source parsing; rebuild with BookParseOptions or use BookWorkspace::set_smart_punctuation",
            ));
        }
        Ok(())
    }

    /// Reader-visible full-content search index for the retained expanded book.
    ///
    /// Reuses the exact index embedded in HTML-site exports, including code,
    /// tables, mathematics, referenced notes and actual chapter/fragment IDs.
    /// No pages are rendered and no image or font resources are inspected.
    ///
    /// # Errors
    /// Rejects invalid chapter paths, more than 250,000 searchable entries,
    /// or an index larger than 32 MiB. Never returns a truncated index.
    pub fn search_index_json(&self) -> Result<String> {
        self.validate_source_options()?;
        site_search::index_json(&self.book)
    }

    /// Current shared render options.
    #[must_use]
    pub fn options(&self) -> &WasmRenderOptions {
        &self.options
    }

    /// Configure subsequent renders without reparsing source documents.
    /// Changing `smart_punctuation` requires rebuilding with `BookParseOptions`
    /// or calling `BookWorkspace::set_smart_punctuation`; mismatched renders fail.
    pub fn options_mut(&mut self) -> &mut WasmRenderOptions {
        &mut self.options
    }

    /// Add or replace one host image. Replacement is atomic on validation
    /// failure and preserves the position of an existing destination.
    ///
    /// # Errors
    /// Rejects empty keys/payloads, images over 32 MiB, more than 4096 assets,
    /// or an aggregate image payload over 128 MiB.
    pub fn set_image(&mut self, destination: &str, bytes: Vec<u8>) -> Result<()> {
        let key = destination.trim();
        if key.is_empty() || bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            return Err(invalid(
                "image needs a nonempty destination and 1..=32 MiB of bytes",
            ));
        }
        let assets = &mut self.options.pdf_image_assets;
        let total = validate_assets(assets)?;
        let existing = assets
            .iter()
            .position(|asset| asset.destination.trim() == key);
        let old_len = existing.map_or(0, |index| assets[index].bytes.len());
        let projected = total - old_len + bytes.len();
        if projected > MAX_TOTAL_IMAGE_BYTES || (existing.is_none() && assets.len() >= MAX_IMAGES) {
            return Err(invalid("images exceed the 128 MiB or 4096-asset limit"));
        }
        let asset = PdfImageAsset {
            destination: key.to_string(),
            bytes,
        };
        if let Some(index) = existing {
            assets[index] = asset;
        } else {
            assets.push(asset);
        }
        Ok(())
    }

    /// Render one continuous PDF, resolving chapter-relative image assets.
    ///
    /// # Errors
    /// Returns path, asset-budget, or renderer validation failures.
    pub fn render_pdf(&self) -> Result<Vec<u8>> {
        self.validate_source_options()?;
        validate_assets(&self.options.pdf_image_assets)?;
        render_book_pdf(&self.book, &self.options.pdf_options())
    }

    /// Render one PDF with source-fidelity findings and actual pagination
    /// provenance. Byte output is identical to [`Self::render_pdf`].
    ///
    /// Parser findings remain available separately in [`Self::source_diagnostics`]
    /// with their chapter-specific source coordinates.
    ///
    /// # Errors
    /// See [`Self::render_pdf`].
    pub fn render_pdf_reported(&self) -> Result<BookPdfRenderReport> {
        self.validate_source_options()?;
        render_book_pdf_reported(&self.book, &self.options.pdf_options())
    }

    /// Render one EPUB with one spine item per chapter and packaged images.
    ///
    /// # Errors
    /// Returns asset-budget or EPUB validation failures.
    pub fn render_epub(&self) -> Result<Vec<u8>> {
        self.validate_source_options()?;
        validate_assets(&self.options.pdf_image_assets)?;
        crate::epub::render_book_epub(&self.book, &self.options.html_options())
    }

    /// Render a complete HTML site as a deterministic ZIP archive.
    ///
    /// # Errors
    /// Returns path, asset-budget, output-budget, or HTML rendering failures.
    pub fn render_site(&self) -> Result<Vec<u8>> {
        self.validate_source_options()?;
        validate_assets(&self.options.pdf_image_assets)?;
        render_book_site(&self.book, &self.options.html_options())
    }
}

/// Assemble a PDF document while resolving images against each chapter's
/// source directory. A matching book-relative asset takes precedence over an
/// unqualified fallback key. Missing, external, malformed, and unsafe URLs
/// remain unchanged and still pass through the PDF renderer's URL policy.
///
/// Both the book and asset bytes are borrowed. The AST is cloned only once;
/// no image payloads are cloned or given synthetic aliases. Use the returned
/// document with the same asset list in `PdfOptions.image_assets`.
///
/// # Errors
/// Rejects invalid/duplicate chapter paths and asset-budget violations.
pub fn book_pdf_document_with_assets(book: &Book, assets: &[PdfImageAsset]) -> Result<Document> {
    let sources = checked_paths(book)?;
    validate_assets(assets)?;
    let keys = asset_keys(assets);
    Ok(merge::assemble_with(book, |index, blocks| {
        resolve_images(blocks, &sources[index], &keys);
    }))
}

/// Render a PDF book with chapter-local citations, images, and navigation.
/// Known chapter links and fragment-only links bind to actual PDF heading or
/// referenced-footnote destinations, including notes moved to an endnote
/// fallback. Source footnote anchors use the HTML spelling `#fn-label`; labels
/// remain scoped to their chapter. Missing or ambiguous note anchors never
/// capture another chapter's citation or an identically named heading.
/// A bare link to a chapter without a leading heading adds its chapter title
/// as the landing heading. Missing local anchors remain inert; external URLs
/// and all caller-provided typography/metadata options are preserved.
///
/// # Errors
/// Returns book validation, PDF renderer, or destination-binding errors.
pub fn render_book_pdf(book: &Book, options: &PdfOptions) -> Result<Vec<u8>> {
    let document = book_pdf_document_with_assets(book, &options.image_assets)?;
    pdf_links::render(book, document, options)
}

/// Render a chapter-aware PDF and retain actual layout provenance and fidelity
/// warnings. Images, citations and destinations use the same preparation and
/// writer as [`render_book_pdf`]; reporting does not change output bytes.
///
/// # Errors
/// See [`render_book_pdf`].
pub fn render_book_pdf_reported(book: &Book, options: &PdfOptions) -> Result<BookPdfRenderReport> {
    let document = book_pdf_document_with_assets(book, &options.image_assets)?;
    pdf_links::render_reported(book, document, options, crate::PdfASettings::OFF)
}

/// Read the page count from our writer's final catalog and page-tree objects.
/// Native publication budgets include generated contents and all note pages.
#[cfg(feature = "cli")]
pub(crate) fn emitted_pdf_page_count(bytes: &[u8]) -> Option<u64> {
    pdf_links::page_count(bytes)
}

/// Render once and read the actual emitted page count for the CLI receipt.
/// This includes generated contents/landing pages and all footnote pages.
#[cfg(feature = "cli")]
pub(super) fn render_book_pdf_counted(
    book: &Book,
    options: &PdfOptions,
) -> Result<(Vec<u8>, u64, Vec<crate::RenderWarning>)> {
    render_book_pdf_counted_configured(book, options, crate::PdfASettings::OFF)
}

/// Preserve chapter destinations and actual warnings for archival emission too.
#[cfg(feature = "cli")]
pub(super) fn render_book_pdf_counted_configured(
    book: &Book,
    options: &PdfOptions,
    settings: crate::PdfASettings,
) -> Result<(Vec<u8>, u64, Vec<crate::RenderWarning>)> {
    let document = book_pdf_document_with_assets(book, &options.image_assets)?;
    let report = pdf_links::render_reported(book, document, options, settings)?;
    let pages = emitted_pdf_page_count(&report.bytes)
        .ok_or_else(|| invalid("could not read the emitted PDF page count"))?;
    Ok((report.bytes, pages, report.warnings))
}

/// Render a self-contained HTML page per chapter, shared navigation, a landing
/// page, an offline search page, and a chapter-addressed search index into one deterministic ZIP.
///
/// Each page receives its chapter title and optional frontmatter language.
/// The book-level title labels the landing page. The search index nests the
/// existing per-document index under an explicit source/output path, avoiding
/// merged-document heading IDs that do not exist in any chapter page.
/// Chapter links bind to exact normalized source paths, never merely to a
/// matching flattened output name. Unknown files remain unknown.
///
/// # Errors
/// Rejects invalid/duplicate paths or output names, invalid assets, and more
/// than 256 MiB of uncompressed site content. `BookChapter.out_name` must agree
/// with the generated name used by `build_book`.
pub fn render_book_site(book: &Book, options: &HtmlOptions) -> Result<Vec<u8>> {
    let (archive, _) = site_archive(book, options)?;
    Ok(archive.finish())
}

// One canonical emitter for plain site ZIPs and publication ZIPs with receipts.
// Keep the writer open so callers can add bounded metadata without parsing,
// copying, or regenerating a finished archive.
fn site_archive(book: &Book, options: &HtmlOptions) -> Result<(ZipWriter, usize)> {
    let sources = checked_paths(book)?;
    validate_assets(&options.image_assets)?;
    let mut output_names = BTreeSet::new();
    for (chapter, source) in book.chapters.iter().zip(&sources) {
        if chapter.out_name != out_name(source)
            || chapter.out_name.len() > 255
            || chapter.out_name.eq_ignore_ascii_case("index.html")
            || !output_names.insert(chapter.out_name.to_ascii_lowercase())
        {
            return Err(invalid(
                "invalid, nonportable, or colliding HTML output filename",
            ));
        }
    }
    // Source identity is not recoverable from flattened output names: a/b.md
    // and a__b.md both produce a__b.html. Build the exact map once per export.
    let known: BTreeMap<_, _> = sources
        .iter()
        .zip(&book.chapters)
        .map(|(source, chapter)| (source.as_str(), chapter.out_name.as_str()))
        .collect();
    let keys = asset_keys(&options.image_assets);
    // One AST copy for the entire site, not an extra copy per transformation.
    let mut chapters = book.chapters.clone();
    for (chapter, source) in chapters.iter_mut().zip(&sources) {
        chapter.path.clone_from(source);
    }
    paths::canonicalize(&mut chapters);
    let mut page_options = options.clone();
    let mut archive = ZipWriter::new();
    let mut total = 0usize;
    let search = site_search::index_json(book)?;
    add_site_bytes(&mut total, search.len())?;
    for (index, chapter) in chapters.iter_mut().enumerate() {
        resolve_site_links(&mut chapter.doc.blocks, &sources[index], &known);
        resolve_images(&mut chapter.doc.blocks, &sources[index], &keys);
        page_options.title = Some(chapter.title.clone());
        page_options.author = options.author.clone().or_else(|| {
            chapter
                .frontmatter
                .as_ref()
                .and_then(|frontmatter| frontmatter.author.clone())
        });
        page_options.lang = chapter
            .frontmatter
            .as_ref()
            .and_then(|frontmatter| frontmatter.lang.clone())
            .or_else(|| options.lang.clone());
        let html = render_html_document(&chapter.doc, &page_options)?;
        let html = inject_book_nav(&html, book, &chapter.out_name);
        let html = site_search::inject_link(&html);
        add_site_bytes(&mut total, html.len())?;
        archive.add_deflated(&chapter.out_name, html.as_bytes());
    }
    archive.add_deflated("search-index.json", search.as_bytes());
    let first = &book.chapters[0];
    let search_page = site_search::page(
        &search,
        options.title.as_deref().unwrap_or(&first.title),
        options.lang.as_deref(),
    )?;
    add_site_bytes(&mut total, search_page.len())?;
    archive.add_deflated(site_search::PAGE_NAME, search_page.as_bytes());
    let first_name = super::escape_attr_pub(&first.out_name);
    let title = super::escape_text_pub(options.title.as_deref().unwrap_or(&first.title));
    let landing = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0; url={first_name}\"><title>{title}</title></head><body><p>Open <a href=\"{first_name}\">{title}</a>.</p></body></html>\n"
    );
    add_site_bytes(&mut total, landing.len())?;
    archive.add_deflated("index.html", landing.as_bytes());
    Ok((archive, total))
}

fn invalid(message: &str) -> RenderError {
    RenderError::InvalidInput(format!("book: {message}"))
}

fn checked_paths(book: &Book) -> Result<Vec<String>> {
    if book.chapters.is_empty() || book.chapters.len() > MAX_CHAPTERS {
        return Err(invalid("expected between 1 and 4096 chapters"));
    }
    let mut seen = BTreeSet::new();
    let mut sources = Vec::with_capacity(book.chapters.len());
    for chapter in &book.chapters {
        let source = paths::source_path(&chapter.path)
            .ok_or_else(|| invalid("invalid or escaping chapter source path"))?;
        if !seen.insert(source.clone()) {
            return Err(invalid("duplicate normalized chapter source path"));
        }
        sources.push(source);
    }
    Ok(sources)
}

fn validate_assets(assets: &[PdfImageAsset]) -> Result<usize> {
    if assets.len() > MAX_IMAGES {
        return Err(invalid("more than 4096 image assets"));
    }
    let mut total = 0usize;
    for asset in assets {
        if asset.destination.trim().is_empty()
            || asset.bytes.is_empty()
            || asset.bytes.len() > MAX_IMAGE_BYTES
        {
            return Err(invalid(
                "image needs a nonempty destination and 1..=32 MiB of bytes",
            ));
        }
        total = total
            .checked_add(asset.bytes.len())
            .ok_or_else(|| invalid("image size overflow"))?;
        if total > MAX_TOTAL_IMAGE_BYTES {
            return Err(invalid("image payloads exceed the 128 MiB limit"));
        }
    }
    Ok(total)
}

fn asset_keys(assets: &[PdfImageAsset]) -> BTreeSet<&str> {
    assets
        .iter()
        .map(|asset| asset.destination.trim())
        .collect()
}

pub(super) fn resolve_site_links(blocks: &mut [Block], source: &str, known: &BTreeMap<&str, &str>) {
    crate::safe_html::visit_destinations(blocks, &mut |dest, kind| {
        if kind == crate::safe_html::UrlKind::Link
            && let Some((target, suffix)) =
                paths::chapter_destination(source, dest, |path| known.contains_key(path))
            && let Some(output) = known.get(target.as_str())
        {
            *dest = format!("{output}{suffix}");
        }
    });
}

fn resolve_images(blocks: &mut [Block], source: &str, keys: &BTreeSet<&str>) {
    crate::safe_html::visit_destinations(blocks, &mut |dest, kind| {
        if kind == crate::safe_html::UrlKind::Image
            && let Some(key) = qualified_image_key(source, dest, |key| keys.contains(key))
        {
            *dest = key;
        }
    });
}

/// Source-relative image keys take precedence only when the host supplied that
/// exact key. Otherwise rendering retains the literal destination for its
/// direct-key fallback. Source refactoring uses this same selection policy.
pub(crate) fn qualified_image_key(
    source: &str,
    destination: &str,
    contains: impl FnOnce(&str) -> bool,
) -> Option<String> {
    let (target, suffix) = paths::destination(source, destination)?;
    let key = format!("{target}{suffix}");
    contains(&key).then_some(key)
}

// Links and images share structural traversal, not destination semantics.
// In particular, an image whose URL resembles a chapter must remain an image
// asset, and a link around an image must visit both distinct nodes.
#[cfg(test)]
fn walk_inline_nodes(blocks: &mut [Block], visit: &mut impl FnMut(&mut Inline)) {
    for block in blocks {
        match block {
            Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
                visit_inline_nodes(inlines, visit);
            }
            Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                walk_inline_nodes(inner, visit);
            }
            Block::List(list) => {
                for item in &mut list.items {
                    walk_inline_nodes(&mut item.blocks, visit);
                }
            }
            Block::Table(table) => {
                for cell in &mut table.head {
                    visit_inline_nodes(cell, visit);
                }
                for row in &mut table.rows {
                    for cell in row {
                        visit_inline_nodes(cell, visit);
                    }
                }
            }
            Block::DefinitionList(items) => {
                for item in items {
                    for inlines in item.terms.iter_mut().chain(&mut item.definitions) {
                        visit_inline_nodes(inlines, visit);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
fn visit_inline_nodes(inlines: &mut [Inline], visit: &mut impl FnMut(&mut Inline)) {
    for inline in inlines {
        visit(inline);
        match inline {
            Inline::Emphasis(inner)
            | Inline::Strong(inner)
            | Inline::Strikethrough(inner)
            | Inline::Link { content: inner, .. } => visit_inline_nodes(inner, visit),
            _ => {}
        }
    }
}

fn add_site_bytes(total: &mut usize, bytes: usize) -> Result<()> {
    *total = total
        .checked_add(bytes)
        .ok_or_else(|| invalid("HTML site size overflow"))?;
    if *total > MAX_SITE_BYTES {
        return Err(invalid("HTML site exceeds the 256 MiB uncompressed limit"));
    }
    Ok(())
}

fn json_string(text: &str) -> String {
    let mut out = String::new();
    let _ = write_json_string(&mut out, text);
    out
}

fn write_json_string(out: &mut impl std::fmt::Write, text: &str) -> std::fmt::Result {
    out.write_char('"')?;
    for ch in text.chars() {
        match ch {
            '"' => out.write_str("\\\""),
            '\\' => out.write_str("\\\\"),
            '\n' => out.write_str("\\n"),
            '\r' => out.write_str("\\r"),
            '\t' => out.write_str("\\t"),
            ch if ch < ' ' => write!(out, "\\u{:04x}", ch as u32),
            ch => out.write_char(ch),
        }?;
    }
    out.write_char('"')
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn renderer() -> BookRenderer {
        BookRenderer::new(&[
            BookInput {
                path: "guide/start.md".into(),
                source: "# Start\n\n![Chart](figure.svg)\n".into(),
            },
            BookInput {
                path: "appendix/end.md".into(),
                source: "# End\n\n![Chart](figure.svg)\n".into(),
            },
        ])
        .unwrap()
    }

    fn svg(width: u32) -> Vec<u8> {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"10\"><rect width=\"{width}\" height=\"10\"/></svg>").into_bytes()
    }

    #[test]
    fn identical_image_basenames_resolve_in_their_own_chapters() {
        let mut renderer = renderer();
        renderer.set_image("guide/figure.svg", svg(10)).unwrap();
        renderer.set_image("appendix/figure.svg", svg(20)).unwrap();
        let before = renderer.book.chapters[0].doc.clone();
        let prepared =
            book_pdf_document_with_assets(&renderer.book, &renderer.options.pdf_image_assets)
                .unwrap();
        let images: Vec<_> = prepared
            .blocks
            .iter()
            .filter_map(|block| {
                if let Block::Paragraph(inlines) = block {
                    inlines.iter().find_map(|inline| {
                        if let Inline::Image { dest, .. } = inline {
                            Some(dest.as_str())
                        } else {
                            None
                        }
                    })
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(images, vec!["guide/figure.svg", "appendix/figure.svg"]);
        assert_eq!(renderer.book.chapters[0].doc, before);
    }

    #[test]
    fn missing_external_and_unsafe_image_urls_are_not_reinterpreted() {
        let mut doc = crate::parse_markdown(
            "![A](figure.svg) ![B](https://host/image.svg) ![C](javascript:bad)",
        );
        let before = doc.clone();
        let keys = BTreeSet::from(["figure.svg", "https://host/image.svg", "javascript:bad"]);
        resolve_images(&mut doc.blocks, "guide/start.md", &keys);
        assert_eq!(
            doc, before,
            "unqualified fallback and URL policy must be preserved"
        );
    }

    #[test]
    fn image_replacement_is_atomic_and_does_not_duplicate_payloads() {
        let mut renderer = renderer();
        renderer.set_image(" figure.svg ", svg(10)).unwrap();
        renderer.set_image("figure.svg", svg(20)).unwrap();
        assert_eq!(renderer.options.pdf_image_assets.len(), 1);
        assert_eq!(renderer.options.pdf_image_assets[0].bytes, svg(20));
        let before = renderer.options.pdf_image_assets.clone();
        assert!(renderer.set_image("figure.svg", vec![]).is_err());
        assert_eq!(renderer.options.pdf_image_assets, before);
    }

    #[test]
    fn render_validation_cannot_be_bypassed_via_mutable_options() {
        let mut renderer = renderer();
        renderer.options_mut().pdf_image_assets.push(PdfImageAsset {
            destination: "bad.svg".into(),
            bytes: vec![],
        });
        assert!(renderer.render_pdf().is_err());
        assert!(renderer.render_epub().is_err());
        assert!(renderer.render_site().is_err());
    }

    #[test]
    fn one_parsed_book_renders_all_formats_deterministically() {
        let mut renderer = renderer();
        renderer.options_mut().custom_css = Some(".fmd { line-height: 1.6; }".into());
        renderer.set_image("guide/figure.svg", svg(10)).unwrap();
        renderer.set_image("appendix/figure.svg", svg(20)).unwrap();
        let pdf = renderer.render_pdf().unwrap();
        let epub = renderer.render_epub().unwrap();
        let site = renderer.render_site().unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(epub.starts_with(b"PK\x03\x04"));
        assert!(site.starts_with(b"PK\x03\x04"));
        assert_eq!(pdf, renderer.render_pdf().unwrap());
        assert_eq!(epub, renderer.render_epub().unwrap());
        assert_eq!(site, renderer.render_site().unwrap());
    }

    #[test]
    fn json_metadata_escaping_preserves_controls_and_unicode() {
        assert_eq!(json_string("a\n\t\0\"\\中"), "\"a\\n\\t\\u0000\\\"\\\\中\"");
    }

    fn link(dest: &str) -> Inline {
        Inline::Link {
            dest: dest.into(),
            title: None,
            content: vec![Inline::Text("Chapter".into())],
        }
    }

    fn link_destinations(blocks: &mut [Block]) -> Vec<String> {
        let mut destinations = Vec::new();
        walk_inline_nodes(blocks, &mut |inline| {
            if let Inline::Link { dest, .. } = inline {
                destinations.push(dest.clone());
            }
        });
        destinations
    }

    #[test]
    fn site_links_require_exact_source_identity_not_flattened_output_names() {
        let known = BTreeMap::from([
            ("a/b.md", "a__b.html"),
            ("target.md", "target.html"),
            ("LICENSE", "LICENSE.html"),
        ]);
        let mut blocks = vec![Block::Paragraph(
            [
                "/a__b.md",
                "/target.markdown",
                "/a/b.md#part",
                "../target?print#part",
                "/LICENSE",
                "https://host/target.md",
                "#target",
            ]
            .into_iter()
            .map(link)
            .collect(),
        )];
        resolve_site_links(&mut blocks, "guide/start.md", &known);
        assert_eq!(
            link_destinations(&mut blocks),
            [
                "/a__b.md",
                "/target.markdown",
                "a__b.html#part",
                "target.html?print#part",
                "LICENSE.html",
                "https://host/target.md",
                "#target",
            ]
        );
    }

    #[test]
    fn site_aliases_preserve_ambiguity_and_explicit_directory_intent() {
        let known = BTreeMap::from([
            ("manual.md", "manual.html"),
            ("manual/index.md", "manual__index.html"),
        ]);
        let mut blocks = vec![Block::Paragraph(vec![
            link("/manual"),
            link("/manual/#intro"),
            link("/manual.md#intro"),
        ])];
        resolve_site_links(&mut blocks, "guide/start.md", &known);
        assert_eq!(
            link_destinations(&mut blocks),
            ["/manual", "manual__index.html#intro", "manual.html#intro",]
        );
    }

    #[test]
    fn site_and_asset_transforms_visit_every_container_without_conflating_roles() {
        use crate::{Align, DefinitionItem, List, ListItem, Table};

        let image = Inline::Image {
            dest: "../target".into(),
            title: None,
            alt: "Asset".into(),
        };
        let linked_image = Inline::Link {
            dest: "../target#heading".into(),
            title: None,
            content: vec![Inline::Strong(vec![Inline::Emphasis(vec![
                Inline::Strikethrough(vec![image.clone()]),
            ])])],
        };
        let mut blocks = vec![
            Block::Heading {
                level: 1,
                inlines: vec![linked_image.clone()],
            },
            Block::BlockQuote(vec![Block::List(List {
                ordered: false,
                start: 1,
                tight: true,
                items: vec![ListItem {
                    task: None,
                    blocks: vec![Block::Paragraph(vec![linked_image.clone()])],
                }],
            })]),
            Block::Table(Table {
                col_spans: Vec::new(),
                row_spans: Vec::new(),
                align: vec![Align::Left],
                head: vec![vec![linked_image.clone()]],
                rows: vec![vec![vec![linked_image.clone()]]],
            }),
            Block::DefinitionList(vec![DefinitionItem {
                terms: vec![vec![linked_image.clone()]],
                definitions: vec![vec![linked_image.clone()]],
            }]),
            Block::FootnoteDefinition {
                id: "note".into(),
                blocks: vec![Block::Paragraph(vec![linked_image])],
            },
            Block::Paragraph(vec![image]),
            Block::CodeBlock {
                lang: None,
                code: "[not a link](../target)".into(),
            },
        ];
        let code = blocks.last().cloned();
        let known = BTreeMap::from([("target.md", "target.html")]);
        resolve_site_links(&mut blocks, "guide/start.md", &known);
        assert_eq!(
            link_destinations(&mut blocks),
            vec!["target.html#heading"; 7]
        );
        let mut image_count = 0;
        walk_inline_nodes(&mut blocks, &mut |inline| {
            if let Inline::Image { dest, .. } = inline {
                assert_eq!(dest, "../target", "chapter rewriting changed an image");
                image_count += 1;
            }
        });
        assert_eq!(image_count, 8);
        resolve_images(&mut blocks, "guide/start.md", &BTreeSet::from(["target"]));
        walk_inline_nodes(&mut blocks, &mut |inline| {
            if let Inline::Image { dest, .. } = inline {
                assert_eq!(dest, "target");
            }
        });
        assert_eq!(
            link_destinations(&mut blocks),
            vec!["target.html#heading"; 7]
        );
        assert_eq!(blocks.last().cloned(), code);
    }

    #[test]
    fn rendered_html_retains_missing_sources_instead_of_capturing_another_chapter() {
        let inputs = [
            BookInput {
                path: "start.md".into(),
                source: "[Missing](/a__b.md) [Actual](/a/b.md#part)".into(),
            },
            BookInput {
                path: "a/b.md".into(),
                source: "# Part".into(),
            },
        ];
        let book = build_book(&inputs).unwrap();
        let known = book
            .chapters
            .iter()
            .map(|chapter| (chapter.path.as_str(), chapter.out_name.as_str()))
            .collect();
        let original = book.chapters[0].doc.clone();
        let mut document = original.clone();
        resolve_site_links(&mut document.blocks, "start.md", &known);
        let html = render_html_document(&document, &HtmlOptions::default()).unwrap();
        assert!(html.contains("href=\"/a__b.md\""));
        assert!(html.contains("href=\"a__b.html#part\""));
        assert_eq!(book.chapters[0].doc, original);
    }
}
