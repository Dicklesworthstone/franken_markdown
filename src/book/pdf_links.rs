//! Chapter-scoped PDF navigation. Source anchors use the existing heading-ID
//! and footnote inventory, while destinations come from the emitted outlines.
//! Neither title matching nor a prediction of line wrapping/page positions is
//! used to bind links. Footnotes may move without losing their source scope.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::book::{Book, BookPdfDestination, BookPdfRenderReport, BookRenderer, paths};
use crate::search_index::{EntryKind, build_search_index};
use crate::{Block, Document, PdfASettings, PdfEmitOptions, PdfOptions, RenderError, Result};

#[path = "document_pdf_links.rs"]
pub(crate) mod document;
#[path = "pdf_languages.rs"]
mod languages;
#[path = "pdf_link_wire.rs"]
mod wire;

const PREFIX: &str = "fmd-book-pdf-nav/";

fn invalid(message: &str) -> RenderError {
    RenderError::InvalidInput(format!("book_pdf_navigation: {message}"))
}

#[cfg(feature = "cli")]
pub(super) fn page_count(bytes: &[u8]) -> Option<u64> {
    wire::page_count(bytes)
}

pub(super) fn render(book: &Book, document: Document, options: &PdfOptions) -> Result<Vec<u8>> {
    let plan = prepare(book, document, options)?;
    render_plan(plan, options)
}

/// Keep findings from the same chapter-resolved, prepared document, measured
/// lines and writer result. Source inspection does not perform a second layout.
pub(super) fn render_reported(
    book: &Book,
    document: Document,
    options: &PdfOptions,
    settings: PdfASettings,
) -> Result<BookPdfRenderReport> {
    let plan = prepare_configured(book, document, options, settings)?;
    let rendered = render_plan_complete(plan, options, settings, PdfEmitOptions::default(), true)?;
    Ok(BookPdfRenderReport {
        bytes: rendered.bytes,
        pagination: rendered.pagination,
        warnings: rendered.warnings,
    })
}

/// Verify with the same preparation, measured lines and binding as publication.
pub(super) fn verify(
    book: &Book,
    document: Document,
    options: &PdfOptions,
    settings: PdfASettings,
    sources: &crate::book::validation::link_sources::BookLinkSources,
) -> Result<(
    crate::pdf::source_navigation::NavigationRender,
    Vec<BookPdfDestination>,
)> {
    validate_settings(settings)?;
    if settings.strict {
        crate::validate_doc_pdfa_strict(&document)?;
    }
    let plan = prepare_inner(book, document, options, Some(sources))?;
    let mut destinations = Vec::new();
    let rendered = render_plan_complete_inner(
        plan,
        options,
        settings,
        PdfEmitOptions::default(),
        true,
        Some(&mut destinations),
    )?;
    Ok((rendered, destinations))
}

impl BookRenderer {
    /// Render the retained book with its current options and explicit PDF/A settings.
    ///
    /// Uses the same chapter-local images, citations, chapter landings and bound
    /// PDF destinations as [`BookRenderer::render_pdf`]. `PdfASettings::OFF`
    /// preserves ordinary output. PDF/A adds the existing writer's identification
    /// and output intent; it is not an independent conformance certification.
    /// No source is reparsed, and no settings or assets are changed by this call.
    ///
    /// # Errors
    /// Propagates book, asset, font, renderer and navigation-binding failures.
    /// Strict PDF/A checks the assembled source before footnote transformation;
    /// forbidden URI actions cannot hide in unpublished notes. Strict mode with
    /// an `Off` profile is rejected rather than silently ignored.
    pub fn render_pdf_pdfa(&self, settings: PdfASettings) -> Result<Vec<u8>> {
        self.render_pdf_with_options(&self.options().pdf_options(), settings)
    }

    /// Emit a PDF/A-configured book with fidelity findings from the same
    /// chapter-aware layout. Settings describe writer policy, not independent
    /// conformance certification. Ordinary `OFF` output remains byte-identical.
    ///
    /// # Errors
    /// See [`Self::render_pdf_pdfa`].
    pub fn render_pdf_pdfa_reported(&self, settings: PdfASettings) -> Result<BookPdfRenderReport> {
        self.render_pdf_with_options_reported(&self.options().pdf_options(), settings)
    }

    /// Render this parsed book with caller-borrowed PDF options and PDF/A settings.
    ///
    /// Unlike the retained-options convenience methods, this accepts every
    /// [`PdfOptions`] field and borrows image/font payloads without first cloning
    /// them into the retained options. It never updates `self.options()`.
    /// Chapter-local navigation still goes through the book's shared pipeline;
    /// a merged-document render is not an equivalent replacement.
    ///
    /// # Errors
    /// See [`BookRenderer::render_pdf_pdfa`].
    pub fn render_pdf_with_options(
        &self,
        options: &PdfOptions,
        settings: PdfASettings,
    ) -> Result<Vec<u8>> {
        self.validate_source_options()?;
        validate_settings(settings)?;
        let document = super::book_pdf_document_with_assets(self.book(), &options.image_assets)?;
        let plan = prepare_configured(self.book(), document, options, settings)?;
        render_plan_configured(plan, options, settings)
    }

    /// Render with borrowed export-local options, retaining actual pagination
    /// and source-fidelity findings without changing the retained book.
    ///
    /// # Errors
    /// See [`Self::render_pdf_with_options`].
    pub fn render_pdf_with_options_reported(
        &self,
        options: &PdfOptions,
        settings: PdfASettings,
    ) -> Result<BookPdfRenderReport> {
        self.validate_source_options()?;
        validate_settings(settings)?;
        let document = super::book_pdf_document_with_assets(self.book(), &options.image_assets)?;
        render_reported(self.book(), document, options, settings)
    }
}

fn prepare_configured(
    book: &Book,
    document: Document,
    options: &PdfOptions,
    settings: PdfASettings,
) -> Result<Plan> {
    validate_settings(settings)?;
    if settings.strict {
        // Navigation may move/drop footnote bodies. Validate the original
        // assembled source so dormant notes cannot conceal forbidden actions.
        crate::validate_doc_pdfa_strict(&document)?;
    }
    prepare(book, document, options)
}

fn validate_settings(settings: PdfASettings) -> Result<()> {
    if settings.strict && !settings.mode.is_a2b() {
        return Err(crate::pdfa::pdfa_reject(
            "pdf_a_strict_without_profile",
            "strict PDF/A requires the 2b profile",
        ));
    }
    Ok(())
}

fn render_plan_configured(
    plan: Plan,
    options: &PdfOptions,
    settings: PdfASettings,
) -> Result<Vec<u8>> {
    render_plan_with(plan, options, settings, PdfEmitOptions::default())
}

fn render_plan(plan: Plan, options: &PdfOptions) -> Result<Vec<u8>> {
    render_plan_configured(plan, options, PdfASettings::OFF)
}

// The writer reports each source heading's actual destination after all note
// placement, fitting and TOC passes. No bookmark count/order or title matching
// can substitute for that identity: page notes interleave with body headings,
// while oversized notes move and may introduce a generated Notes heading.
fn render_plan_with(
    plan: Plan,
    options: &PdfOptions,
    settings: PdfASettings,
    emit: PdfEmitOptions,
) -> Result<Vec<u8>> {
    render_plan_complete(plan, options, settings, emit, false).map(|rendered| rendered.bytes)
}

fn render_plan_complete(
    plan: Plan,
    options: &PdfOptions,
    settings: PdfASettings,
    emit: PdfEmitOptions,
    diagnostics: bool,
) -> Result<crate::pdf::source_navigation::NavigationRender> {
    render_plan_complete_inner(plan, options, settings, emit, diagnostics, None)
}

fn render_plan_complete_inner(
    plan: Plan,
    options: &PdfOptions,
    settings: PdfASettings,
    emit: PdfEmitOptions,
    diagnostics: bool,
    verification: Option<&mut Vec<BookPdfDestination>>,
) -> Result<crate::pdf::source_navigation::NavigationRender> {
    options.font_assets.validate()?;
    if settings.strict {
        // Match the ordinary archival entrypoint after chapter HTML lowering,
        // while prepare_configured also checks the original unpublished notes.
        crate::validate_doc_pdfa_strict(&plan.document)?;
    }
    let profiled = crate::apply_profile(&plan.document, options.profile);
    let prepared = crate::footnotes::for_pdf_paged_with_backlinks(
        profiled.as_ref(),
        options.footnote_backlinks,
    );
    let language_context =
        plan.languages
            .prepared(&plan.document, profiled.as_ref(), &prepared, options)?;
    let mut rendered = if verification.is_some() {
        crate::pdf::source_navigation::render_verified_with_languages(
            &prepared,
            options,
            settings,
            emit,
            &language_context,
        )?
    } else {
        crate::pdf::source_navigation::render_complete_with_languages(
            &prepared,
            options,
            settings,
            emit,
            false,
            !plan.targets.is_empty(),
            diagnostics,
            &language_context,
        )?
    };
    if plan.targets.is_empty() && verification.is_none() {
        return Ok(rendered);
    }
    let origins = crate::footnotes::heading_origins_for_pdf_paged(&profiled);
    let mut headings = Vec::new();
    collect_headings(&prepared.blocks, &mut headings);
    if headings.len() != origins.len() {
        return Err(invalid(
            "footnote preparation and heading provenance disagree",
        ));
    }
    let navigation = &rendered.navigation;
    let note_ids = if verification.is_some()
        || plan.targets.values().any(|target| {
            matches!(
                target,
                Some(Target::Footnote(_) | Target::FootnoteReference(_))
            )
        }) {
        crate::footnotes::page_note_ids(profiled.as_ref())
    } else {
        BTreeMap::new()
    };
    let emitted: BTreeMap<_, _> = navigation
        .headings
        .iter()
        .filter_map(|(ordinal, destination)| {
            origins
                .get(*ordinal)
                .copied()
                .flatten()
                .map(|source| (source, *destination))
        })
        .collect();
    let resolve = |source: &Target| match source {
        Target::Heading(ordinal) => emitted.get(ordinal).copied(),
        Target::Chapter(scope) => navigation.chapters.get(scope).copied(),
        Target::Footnote(id) => note_ids
            .get(id)
            .and_then(|prepared| navigation.notes.get(prepared))
            .copied(),
        Target::FootnoteReference(id) => note_ids
            .get(id)
            .and_then(|prepared| navigation.note_references.get(prepared))
            .copied(),
    };
    if let Some(destinations) = verification {
        for reference in &plan.references {
            let target = reference.target.as_ref().and_then(&resolve);
            destinations.push(BookPdfDestination {
                chapter: reference.chapter.clone(),
                destination: reference.destination.clone(),
                parsed_destination: reference.parsed_destination.clone(),
                kind: reference.kind,
                source: reference.source.clone(),
                status: if target.is_some() {
                    "resolved"
                } else if reference.checked {
                    "unresolved"
                } else {
                    "unchecked"
                },
                page: target.map(|target| target.page_index + 1),
                y: target.map(|target| target.y),
            });
        }
    }
    let targets = plan
        .targets
        .iter()
        .map(|(uri, source)| (uri.clone(), source.as_ref().and_then(&resolve)))
        .collect();
    rendered.bytes = wire::bind(rendered.bytes, &targets)?;
    Ok(rendered)
}

struct Plan {
    document: Document,
    languages: languages::Plan,
    /// Temporary URI -> immutable source target; None means unresolved.
    targets: BTreeMap<String, Option<Target>>,
    /// Original emitted-source references, independent of deduplicated tokens.
    references: Vec<VerificationReference>,
}

struct VerificationReference {
    chapter: String,
    destination: String,
    parsed_destination: Option<String>,
    kind: &'static str,
    source: crate::book::LinkSourceLocation,
    checked: bool,
    target: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Heading(usize),
    /// First painted body line of a chapter, independent of its source headings.
    Chapter(u32),
    /// Original definition ID after chapter isolation, before note numbering.
    Footnote(String),
    /// The first linked citation of the same chapter-isolated definition.
    FootnoteReference(String),
}

#[derive(Debug, PartialEq, Eq)]
enum LocalTarget {
    Start(usize),
    Fragment(usize, String),
    Unresolved,
}

fn local_target(
    source_index: usize,
    source: &str,
    dest: &str,
    known: &crate::book::ChapterLinkIndex,
) -> Option<LocalTarget> {
    let dest = dest.trim_matches(|c: char| c.is_ascii_whitespace() || c.is_control());
    let (chapter, suffix) = if dest.starts_with(['#', '?']) {
        (source_index, dest.to_string())
    } else {
        known.resolve(source, dest)?
    };
    let fragment = suffix.split_once('#').map(|(_, fragment)| {
        fragment.trim_matches(|c: char| c.is_ascii_whitespace() || c.is_control())
    });
    Some(match fragment {
        None | Some("") => LocalTarget::Start(chapter),
        Some(fragment) => match decode_fragment(fragment) {
            Some(fragment) => LocalTarget::Fragment(chapter, fragment),
            None => LocalTarget::Unresolved,
        },
    })
}

fn decode_fragment(fragment: &str) -> Option<String> {
    crate::anchors::decode_fragment(fragment)
}

/// Assemble source boundaries from chapter lengths, never by searching for
/// PageBreak blocks (chapters can contain their own explicit page breaks).
fn chapter_ranges(book: &Book, document: &Document) -> Result<Vec<Range<usize>>> {
    let mut ranges = Vec::with_capacity(book.chapters.len());
    let mut start = 0usize;
    for (index, chapter) in book.chapters.iter().enumerate() {
        if index > 0 {
            if document.blocks.get(start) != Some(&Block::PageBreak) {
                return Err(invalid(
                    "chapter boundary differs from the assembled document",
                ));
            }
            start = start
                .checked_add(1)
                .ok_or_else(|| invalid("chapter size overflow"))?;
        }
        let end = start
            .checked_add(chapter.doc.blocks.len())
            .filter(|end| *end <= document.blocks.len())
            .ok_or_else(|| invalid("chapter size exceeds the assembled document"))?;
        ranges.push(start..end);
        start = end;
    }
    if start != document.blocks.len() {
        return Err(invalid("unaccounted chapter blocks"));
    }
    Ok(ranges)
}

/// Lower the already assembled chapters independently, after their original
/// boundaries have been validated. Lowering can remove a comment or expand
/// one HTML block into several blocks, so source lengths cannot index the
/// result. Consume the merged blocks to retain scoped notes and resolved
/// images, and carry explicit ranges past authored PageBreak blocks.
fn normalize_chapters(
    document: Document,
    ranges: &[Range<usize>],
    profile: Option<crate::Profile>,
) -> Result<(Document, Vec<Range<usize>>)> {
    let mut original = document.blocks.into_iter();
    let mut blocks = Vec::with_capacity(original.len());
    let mut normalized_ranges = Vec::with_capacity(ranges.len());
    for (index, range) in ranges.iter().enumerate() {
        if index > 0 {
            blocks.push(
                original
                    .next()
                    .ok_or_else(|| invalid("missing chapter break"))?,
            );
        }
        let chapter = Document {
            blocks: original.by_ref().take(range.len()).collect(),
        };
        if chapter.blocks.len() != range.len() {
            return Err(invalid("missing chapter block"));
        }
        // Interpret authored page boundaries before HTML comments disappear.
        // Original chapter ranges still index the source blocks consumed above;
        // profile changes cannot move a boundary into another chapter.
        let chapter = match crate::apply_profile(&chapter, profile) {
            Cow::Borrowed(_) => chapter,
            Cow::Owned(profiled) => profiled,
        };
        let normalized = match crate::safe_html::lower(&chapter) {
            Cow::Borrowed(_) => chapter,
            Cow::Owned(lowered) => lowered,
        };
        let start = blocks.len();
        blocks.extend(normalized.blocks);
        normalized_ranges.push(start..blocks.len());
    }
    if original.next().is_some() {
        return Err(invalid("extra chapter block"));
    }
    Ok((Document { blocks }, normalized_ranges))
}

/// Map source Markdown heading ordinals to their positions after HTML
/// lowering. Raw HTML headings become PDF bookmarks, but HTML publication
/// does not assign them Markdown IDs: they must not consume collision
/// suffixes or capture a Markdown link to a later identically named heading.
fn normalized_heading_positions(blocks: &[Block]) -> (Vec<usize>, usize) {
    fn walk(blocks: &[Block], positions: &mut Vec<usize>, count: &mut usize) {
        for block in blocks {
            match block {
                Block::Heading { .. } => {
                    positions.push(*count);
                    *count += 1;
                }
                Block::HtmlBlock(_) => {
                    let source = Document {
                        blocks: vec![block.clone()],
                    };
                    let lowered = crate::safe_html::lower(&source);
                    let mut headings = Vec::new();
                    collect_headings(&lowered.blocks, &mut headings);
                    *count += headings.len();
                }
                Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                    walk(inner, positions, count);
                }
                Block::List(list) => {
                    for item in &list.items {
                        walk(&item.blocks, positions, count);
                    }
                }
                _ => {}
            }
        }
    }
    let mut positions = Vec::new();
    let mut count = 0;
    walk(blocks, &mut positions, &mut count);
    (positions, count)
}

fn prepare(book: &Book, document: Document, options: &PdfOptions) -> Result<Plan> {
    prepare_inner(book, document, options, None)
}

fn prepare_inner(
    book: &Book,
    document: Document,
    options: &PdfOptions,
    verification: Option<&crate::book::validation::link_sources::BookLinkSources>,
) -> Result<Plan> {
    let sources: Vec<String> = book
        .chapters
        .iter()
        .map(|chapter| {
            paths::source_path(&chapter.path).ok_or_else(|| invalid("invalid chapter path"))
        })
        .collect::<Result<_>>()?;
    let known: BTreeMap<String, usize> = sources
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, source)| (source, index))
        .collect();
    if known.len() != sources.len() {
        return Err(invalid("duplicate chapter path"));
    }
    let known = crate::book::ChapterLinkIndex::new(known);
    let original_ranges = chapter_ranges(book, &document)?;
    let (mut document, ranges) = normalize_chapters(document, &original_ranges, options.profile)?;
    let mut note_chapters = BTreeSet::new();
    let mut reserved = BTreeSet::new();
    let mut candidates = 0usize;
    for (index, range) in ranges.iter().enumerate() {
        walk_links(&mut document.blocks[range.clone()], &mut |dest| {
            reserve_link_nonce(dest, &mut reserved);
            if let Some(target) = local_target(index, &sources[index], dest, &known) {
                candidates += 1;
                match target {
                    LocalTarget::Fragment(chapter, fragment)
                        if fragment.starts_with("fn-") || fragment.starts_with("fnref-") =>
                    {
                        // Inventory only chapters addressed through the HTML
                        // note-ID namespace. The inventory, not the prefix,
                        // decides whether an unambiguous note actually exists.
                        note_chapters.insert(chapter);
                    }
                    _ => {}
                }
            }
        });
    }
    if candidates == 0 && verification.is_none() {
        return Ok(Plan {
            languages: languages::Plan::new(book, &ranges, &document, options)?,
            document,
            targets: BTreeMap::new(),
            references: Vec::new(),
        });
    }
    // Preserve the established token allocation for literal asset URLs. The
    // binder also checks source-annotation ownership, so encoded SVG anchors
    // cannot impersonate source tokens that this byte scan does not see.
    for asset in &options.image_assets {
        for (start, window) in asset.bytes.windows(PREFIX.len()).enumerate() {
            if window == PREFIX.as_bytes() {
                reserve_nonce(&asset.bytes[start..], &mut reserved);
            }
        }
    }
    let nonce = (0..=reserved.len())
        .find(|candidate| !reserved.contains(candidate))
        .ok_or_else(|| invalid("temporary link namespace exhausted"))?;
    let prefix = format!("{PREFIX}{nonce}/");

    // Chapter landings come from the final writer. They never add visible
    // headings or shift source ordinals merely because a link targets a file.
    let mut aliases = Vec::with_capacity(book.chapters.len());
    let mut base = 0usize;
    for (index, chapter) in book.chapters.iter().enumerate() {
        let (positions, normalized_count) = normalized_heading_positions(&chapter.doc.blocks);
        let mut source_headings = Vec::new();
        collect_headings(&chapter.doc.blocks, &mut source_headings);
        let source_order: Vec<usize> = crate::footnotes::heading_origins_for_pdf(&chapter.doc)
            .into_iter()
            .flatten()
            .collect();
        // Reuse the renderer-aligned ID implementation; only heading content
        // is cloned. Generated chapter/Notes headings do not consume source IDs.
        let headings = source_order
            .iter()
            .map(|&ordinal| {
                source_headings
                    .get(ordinal)
                    .map(|block| (**block).clone())
                    .ok_or_else(|| invalid("source heading ordinal is invalid"))
            })
            .collect::<Result<Vec<_>>>()?;
        let index_entries = build_search_index(&Document { blocks: headings });
        let entries: Vec<_> = index_entries
            .entries
            .into_iter()
            .filter(|entry| entry.kind == EntryKind::Heading)
            .collect();
        if entries.len() != source_order.len() {
            return Err(invalid("heading index drift"));
        }
        let mut map = BTreeMap::new();
        for (entry, ordinal) in entries.into_iter().zip(source_order) {
            let normalized = positions
                .get(ordinal)
                .ok_or_else(|| invalid("normalized heading ordinal is invalid"))?;
            map.insert(entry.anchor, Target::Heading(base + *normalized));
        }
        if verification.is_some() || note_chapters.contains(&index) {
            for anchor in crate::book::validation::footnote_anchors(&chapter.doc) {
                if anchor.occurrences != 1 {
                    // A heading may already own this spelling. HTML regards
                    // the shared ID as ambiguous, so neither target may win.
                    map.remove(&anchor.id);
                    continue;
                }
                let id = if book.chapters.len() > 1 {
                    crate::book::merge::scoped_id(index + 1, &anchor.title)
                } else {
                    anchor.title
                };
                let target = match anchor.kind {
                    crate::book::validation::AnchorKind::Footnote => Target::Footnote(id),
                    crate::book::validation::AnchorKind::FootnoteBackreference => {
                        Target::FootnoteReference(id)
                    }
                    crate::book::validation::AnchorKind::Heading => continue,
                };
                map.insert(anchor.id, target);
            }
        }
        // Compatibility spellings map to the source heading's actual ordinal.
        // Exact emitted IDs (including notes) always retain precedence.
        for (alias, canonical) in crate::anchors::heading_aliases(&chapter.doc).entries() {
            if let Some(target) = map.get(canonical).cloned() {
                map.entry(alias.to_string()).or_insert(target);
            }
        }
        aliases.push(map);
        let chapter_blocks = &document.blocks[ranges[index].clone()];
        let mut assembled = Vec::new();
        collect_headings(chapter_blocks, &mut assembled);
        if assembled.len() != normalized_count {
            return Err(invalid("HTML lowering and heading provenance disagree"));
        }
        base = base
            .checked_add(assembled.len())
            .ok_or_else(|| invalid("heading count overflow"))?;
    }

    let references = if let Some(metadata) = verification {
        verification_references(
            book, options, &sources, &known, &aliases, &document, &ranges, metadata,
        )?
    } else {
        Vec::new()
    };

    let mut tokens: BTreeMap<Option<Target>, String> = BTreeMap::new();
    for (index, range) in ranges.iter().cloned().enumerate() {
        walk_links(&mut document.blocks[range], &mut |dest| {
            let Some(target) = local_target(index, &sources[index], dest, &known) else {
                return;
            };
            let target = match target {
                LocalTarget::Start(chapter) => Some(Target::Chapter(chapter as u32 + 1)),
                LocalTarget::Fragment(chapter, fragment) => aliases
                    .get(chapter)
                    .and_then(|map| map.get(&fragment))
                    .cloned(),
                LocalTarget::Unresolved => None,
            };
            if let Some(token) = tokens.get(&target) {
                dest.clone_from(token);
            } else {
                // Reserve ample ASCII space for an explicit /XYZ destination;
                // these URI bytes are never part of the visible text layer.
                let token = format!("{prefix}{:020}/{}", tokens.len(), "0".repeat(128));
                tokens.insert(target, token.clone());
                *dest = token;
            }
        });
    }
    let targets = tokens
        .into_iter()
        .map(|(target, token)| (token, target))
        .collect();
    let languages = languages::Plan::new(book, &ranges, &document, options)?;
    Ok(Plan {
        document,
        languages,
        targets,
        references,
    })
}

/// Capture normalized PDF references before temporary action interning. PDF
/// retains dormant note bodies as endnotes, so HTML's referenced-note walk
/// cannot supply this inventory. Source ranges use destination/kind occurrence
/// matching with complete counts. Ambiguous HTML duplicates remain unavailable.
#[allow(clippy::too_many_arguments)]
fn verification_references(
    book: &Book,
    options: &PdfOptions,
    sources: &[String],
    known: &crate::book::ChapterLinkIndex,
    aliases: &[BTreeMap<String, Target>],
    document: &Document,
    ranges: &[Range<usize>],
    metadata: &crate::book::validation::link_sources::BookLinkSources,
) -> Result<Vec<VerificationReference>> {
    use crate::book::validation::link_sources::{MAX_PARSED_DESTINATION_BYTES, pdf_references};
    use std::collections::VecDeque;
    let mut out = Vec::new();
    let mut bytes = 0usize;
    let mut parsed_bytes = 0usize;
    let mut source_bytes = 0usize;
    let note_ids = options
        .footnote_backlinks
        .then(|| crate::footnotes::page_note_ids(document));
    for (index, chapter) in book.chapters.iter().enumerate() {
        let original = pdf_references(&chapter.doc.blocks, Some(metadata.chapter(index)))?;
        let mut originals = BTreeMap::<(bool, String), VecDeque<_>>::new();
        let mut display_labels = BTreeMap::new();
        for reference in original {
            let key = if reference.note && book.chapters.len() > 1 {
                crate::book::merge::scoped_id(index + 1, &reference.destination)
            } else {
                reference.destination.clone()
            };
            if reference.note {
                display_labels.insert(key.clone(), reference.destination.clone());
            }
            originals
                .entry((reference.note, key))
                .or_default()
                .push_back(reference);
        }
        let normalized = pdf_references(&document.blocks[ranges[index].clone()], None)?;
        let mut counts = BTreeMap::<(bool, String), usize>::new();
        for reference in &normalized {
            *counts
                .entry((reference.note, reference.destination.clone()))
                .or_default() += 1;
        }
        originals.retain(|key, occurrences| {
            counts.get(key) == Some(&occurrences.len())
                && (occurrences.len() == 1 || occurrences.iter().all(|source| !source.html))
        });
        let mut returns = BTreeSet::new();
        for reference in normalized {
            let original = originals
                .get_mut(&(reference.note, reference.destination.clone()))
                .and_then(VecDeque::pop_front);
            let parsed_destination = original
                .as_ref()
                .and_then(|original| original.parsed_destination.as_deref());
            let source = original.as_ref().map_or_else(
                || reference.source.clone(),
                |original| original.source.clone(),
            );
            let destination = original.as_ref().map_or_else(
                || {
                    display_labels
                        .get(&reference.destination)
                        .filter(|_| reference.note)
                        .cloned()
                        .unwrap_or_else(|| reference.destination.clone())
                },
                |original| original.destination.clone(),
            );
            let (target, checked, kind) = if reference.note {
                (
                    Some(Target::Footnote(reference.destination.clone())),
                    true,
                    "footnote",
                )
            } else {
                let local = local_target(index, &sources[index], &reference.destination, known);
                let checked = local.is_some() || {
                    let dest = reference.destination.trim();
                    let external = dest.starts_with("//")
                        || dest.split_once(':').is_some_and(|(prefix, _)| {
                            prefix
                                .as_bytes()
                                .first()
                                .is_some_and(u8::is_ascii_alphabetic)
                                && prefix.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric()
                                        || matches!(byte, b'+' | b'-' | b'.')
                                })
                        });
                    !external
                        && paths::destination(&sources[index], dest).is_none_or(|(path, _)| {
                            let path = path.to_ascii_lowercase();
                            path.ends_with(".md") || path.ends_with(".markdown")
                        })
                };
                let target = match local {
                    Some(LocalTarget::Start(chapter)) => Some(Target::Chapter(chapter as u32 + 1)),
                    Some(LocalTarget::Fragment(chapter, fragment)) => aliases
                        .get(chapter)
                        .and_then(|map| map.get(&fragment))
                        .cloned(),
                    Some(LocalTarget::Unresolved) | None => None,
                };
                (target, checked, "link")
            };
            // Match note preparation: citations inside existing links have
            // no independent return target, and undefined notes retain their
            // literal source. Keep those authored references in the report;
            // only the generated action depends on this eligibility.
            let return_target = if options.footnote_backlinks
                && reference.linked_note
                && note_ids
                    .as_ref()
                    .is_some_and(|ids| ids.contains_key(&reference.destination))
                && returns.insert(reference.destination.clone())
            {
                Some(Target::FootnoteReference(reference.destination.clone()))
            } else {
                None
            };
            for (target, kind) in std::iter::once((target, kind))
                .chain(return_target.map(|target| (Some(target), "footnote_backreference")))
            {
                let added = sources[index].len().saturating_add(destination.len());
                if out.len() >= 16_384 || added > (1024 * 1024usize).saturating_sub(bytes) {
                    return Err(RenderError::InvalidInput(
                        "book_pdf_verification_limit: references exceed 16384 entries or 1 MiB"
                            .into(),
                    ));
                }
                bytes += added;
                let mut source = source.clone();
                let retained = match &source.source {
                    crate::book::BookSourceLocation::Mapped(ranges) => ranges
                        .iter()
                        .map(|range| range.path.len().saturating_add(32))
                        .sum::<usize>(),
                    crate::book::BookSourceLocation::Unavailable(_) => 0,
                };
                if retained > (2 * 1024 * 1024usize).saturating_sub(source_bytes) {
                    source.source =
                        crate::book::BookSourceLocation::Unavailable("provenance_limit");
                } else {
                    source_bytes += retained;
                }
                let parsed_destination = parsed_destination
                    .filter(|value| {
                        value.len() <= MAX_PARSED_DESTINATION_BYTES.saturating_sub(parsed_bytes)
                    })
                    .map(|value| {
                        parsed_bytes += value.len();
                        value.to_owned()
                    });
                out.push(VerificationReference {
                    chapter: sources[index].clone(),
                    destination: destination.clone(),
                    parsed_destination,
                    kind,
                    source,
                    checked,
                    target,
                });
            }
        }
    }
    Ok(out)
}

fn reserve_link_nonce(destination: &str, reserved: &mut BTreeSet<usize>) {
    // The PDF link policy trims these characters before serializing URI
    // actions. Reserve that emitted spelling, not the unnormalized AST value.
    let destination =
        destination.trim_matches(|ch: char| ch.is_ascii_whitespace() || ch.is_control());
    reserve_nonce(destination.as_bytes(), reserved);
}

fn reserve_nonce(bytes: &[u8], reserved: &mut BTreeSet<usize>) {
    let Some(rest) = bytes.strip_prefix(PREFIX.as_bytes()) else {
        return;
    };
    let length = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    if length == 0 || rest.get(length) != Some(&b'/') {
        return;
    }
    if let Some(nonce) = std::str::from_utf8(&rest[..length])
        .ok()
        .and_then(|s| s.parse().ok())
    {
        reserved.insert(nonce);
    }
}

fn collect_headings<'a>(blocks: &'a [Block], out: &mut Vec<&'a Block>) {
    for block in blocks {
        match block {
            Block::Heading { .. } => out.push(block),
            Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                collect_headings(inner, out);
            }
            Block::List(list) => {
                for item in &list.items {
                    collect_headings(&item.blocks, out);
                }
            }
            _ => {}
        }
    }
}

fn walk_links(blocks: &mut [Block], visit: &mut impl FnMut(&mut String)) {
    crate::safe_html::visit_destinations(blocks, &mut |dest, kind| {
        if kind == crate::safe_html::UrlKind::Link {
            visit(dest);
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../tests/support/pdf_content.rs"]
mod pdf_content;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::book::{BookInput, book_pdf_document, build_book};

    fn book(chapters: &[(&str, &str)]) -> Book {
        build_book(
            &chapters
                .iter()
                .map(|(path, source)| BookInput {
                    path: (*path).into(),
                    source: (*source).into(),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    fn resolved(plan: &mut Plan) -> Vec<Option<usize>> {
        let mut out = Vec::new();
        walk_links(&mut plan.document.blocks, &mut |dest| {
            if let Some(target) = plan.targets.get(dest) {
                out.push(match target {
                    Some(Target::Heading(ordinal)) => Some(*ordinal),
                    Some(
                        Target::Chapter(_) | Target::Footnote(_) | Target::FootnoteReference(_),
                    ) => {
                        panic!("expected a heading target")
                    }
                    None => None,
                });
            }
        });
        out
    }

    #[test]
    fn duplicate_titles_keep_local_and_cross_chapter_scope() {
        let book = book(&[
            (
                "guide/one.md",
                "# Same\n\n[self](#same) [next](two.md#same)\n\n## Same\n\n[second](#same-2)",
            ),
            (
                "guide/two.md",
                "# Same\n\n[here](#same) [back](one.md#same-2)",
            ),
        ]);
        let original = book.chapters[0].doc.clone();
        let mut plan = prepare(&book, book_pdf_document(&book), &PdfOptions::default()).unwrap();
        assert_eq!(
            resolved(&mut plan),
            vec![Some(0), Some(2), Some(1), Some(2), Some(1)]
        );
        assert_eq!(book.chapters[0].doc, original);
    }

    #[test]
    fn raw_html_anchors_share_chapter_scope_without_mutating_the_html_source() {
        let book = book(&[
            (
                "guide/one.md",
                "# Same\n\nInline <a href='two.md?print=1&amp;x=2#same'>next</a>.\n\n<div><a href='#same'>self</a><a href='two.md#absent'>missing</a><a href='https://example.org/'>web</a></div>\n",
            ),
            ("guide/two.md", "# Same\n\n<a href='one.md#same'>back</a>\n"),
        ]);
        let originals: Vec<_> = book
            .chapters
            .iter()
            .map(|chapter| chapter.doc.clone())
            .collect();
        let html =
            crate::render_html_document(&book.chapters[0].doc, &crate::HtmlOptions::default())
                .unwrap();
        let document = book_pdf_document(&book);
        let mut plan = prepare(&book, document, &PdfOptions::default()).unwrap();
        assert_eq!(resolved(&mut plan), [Some(1), Some(0), None, Some(0)]);
        let mut external = 0;
        walk_links(&mut plan.document.blocks, &mut |dest| {
            external += usize::from(dest == "https://example.org/");
        });
        assert_eq!(external, 1);
        assert_eq!(
            book.chapters
                .iter()
                .map(|chapter| &chapter.doc)
                .collect::<Vec<_>>(),
            originals.iter().collect::<Vec<_>>()
        );
        assert_eq!(
            crate::render_html_document(&book.chapters[0].doc, &crate::HtmlOptions::default())
                .unwrap(),
            html
        );
    }

    #[test]
    fn links_removed_by_pdf_lowering_never_insert_a_chapter_title() {
        for source in [
            "<pre><code><a href='two.md'>example</a></code></pre>",
            "Before <code><a href='two.md'>example</a></code> after.",
            "Before <kbd><a href='two.md'>example</a></kbd> after.",
            "Before <samp><a href='two.md'>example</a></samp> after.",
            "Before <tt><a href='two.md'>example</a></tt> after.",
            "Before <code>[example](two.md)</code> after.",
            "<a href='two.md'/>",
        ] {
            let book = book(&[
                ("one.md", source),
                ("two.md", "Target chapter begins with prose."),
            ]);
            let options = PdfOptions::default();
            let document = book_pdf_document(&book);
            let expected = crate::render_pdf_document(&document, &options).unwrap();
            let plan = prepare(&book, document, &options).unwrap();
            assert!(plan.targets.is_empty(), "dormant link in {source}");
            let mut headings = Vec::new();
            collect_headings(&plan.document.blocks, &mut headings);
            assert!(headings.is_empty(), "no generated heading for {source}");
            // A book always carries chapter bookmarks, including when HTML
            // lowering removes every candidate link. That metadata differs
            // from a standalone merged PDF, but must never paint a title or
            // change page geometry, glyphs, fonts, paths or resource payloads.
            let actual = render_plan(plan, &options).unwrap();
            pdf_content::assert_same_paint(&actual, &expected);
            assert_bound_links(&actual, 0);
            let pdf = String::from_utf8_lossy(&actual);
            assert!(pdf.contains("/Outlines "), "chapter metadata for {source}");
            assert!(
                pdf.contains("/Title (one)"),
                "first chapter bookmark for {source}"
            );
            assert!(
                pdf.contains("/Title (two)"),
                "second chapter bookmark for {source}"
            );
        }
    }

    fn assert_bound_links(bytes: &[u8], count: usize) {
        let pdf = String::from_utf8_lossy(bytes);
        assert!(!pdf.contains(PREFIX));
        let links: Vec<_> = pdf.split("/Subtype /Link").skip(1).collect();
        assert_eq!(links.len(), count);
        for link in links {
            let dictionary = link.split_once("endobj").unwrap().0;
            assert!(
                dictionary.contains("/Dest ["),
                "bound page destination: {dictionary}"
            );
            assert!(!dictionary.contains("/S /URI"));
        }
    }

    #[test]
    fn raw_html_headings_and_links_render_with_matching_pdf_provenance() {
        let book = book(&[
            (
                "one.md",
                "<h1>Raw heading</h1>\n\n<a href='two.md#target'>Next</a>\n\n> <div><h2>Nested raw heading</h2></div>\n",
            ),
            ("two.md", "# Target\n\n<a href='one.md'>Back</a>\n"),
        ]);
        let options = PdfOptions::default();
        let mut plan = prepare(&book, book_pdf_document(&book), &options).unwrap();
        let mut targets = Vec::new();
        walk_links(&mut plan.document.blocks, &mut |dest| {
            if let Some(target) = plan.targets.get(dest) {
                targets.push(target.clone());
            }
        });
        // The explicit fragment addresses a source heading; the bare file
        // link addresses that chapter's actual first painted body line.
        assert_eq!(
            targets,
            [Some(Target::Heading(2)), Some(Target::Chapter(1))]
        );
        assert_bound_links(&render_plan(plan, &options).unwrap(), 2);
    }

    #[test]
    fn raw_html_bookmarks_do_not_capture_markdown_heading_ids() {
        let book = book(&[
            ("one.md", "# Source\n\n<a href='two.md#same'>Next</a>\n"),
            (
                "two.md",
                "<h1>Same</h1>\n\n# Same\n\n<a href='#same'>Self</a>\n",
            ),
        ]);
        let options = PdfOptions::default();
        let mut plan = prepare(&book, book_pdf_document(&book), &options).unwrap();
        // The raw heading is PDF ordinal 1; both source links address the
        // native Markdown heading, whose chapter-local HTML ID is still same.
        assert_eq!(resolved(&mut plan), [Some(2), Some(2)]);
        assert_bound_links(&render_plan(plan, &options).unwrap(), 2);
    }

    #[test]
    fn normalization_retains_merged_notes_assets_and_authored_page_breaks() {
        let mut book = book(&[
            (
                "guide/one.md",
                "# One\n\nReference[^n].\n\n<div><img src='../image.svg' alt='asset'><a href='../two.md#target'>Next</a></div>\n\n[^n]: <div><h2>Raw note heading</h2><a href='../two.md#target'>Note link</a></div>\n",
            ),
            (
                "two.md",
                "# Target\n\nAnother[^n].\n\n[^n]: Separate note.\n",
            ),
        ]);
        book.chapters[0].doc.blocks.insert(1, Block::PageBreak);
        let options = PdfOptions {
            image_assets: vec![crate::PdfImageAsset::new(
                "image.svg",
                br#"<svg width="20" height="10"><rect width="20" height="10"/></svg>"#.to_vec(),
            )],
            ..PdfOptions::default()
        };
        let document =
            crate::book::book_pdf_document_with_assets(&book, &options.image_assets).unwrap();
        let plan = prepare(&book, document, &options).unwrap();
        assert_eq!(
            plan.document
                .blocks
                .iter()
                .filter(|block| **block == Block::PageBreak)
                .count(),
            2
        );
        let notes: Vec<_> = plan
            .document
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::FootnoteDefinition { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notes, ["fmd-book-1-n", "fmd-book-2-n"]);
        let mut asset_keys = Vec::new();
        let mut inspected = plan.document.clone();
        crate::safe_html::visit_destinations(&mut inspected.blocks, &mut |dest, kind| {
            if kind == crate::safe_html::UrlKind::Image {
                asset_keys.push(dest.clone());
            }
        });
        assert_eq!(asset_keys, ["image.svg"]);
        assert_bound_links(&render_plan(plan, &options).unwrap(), 4);
    }

    #[test]
    fn paged_book_links_are_identical_between_chunked_and_monolithic_writers() {
        let book = book(&[
            (
                "one.md",
                "# Same\n\nClaim[^n]. [Next](two.md#same) [Note body](#fn-n)\n\n[^n]: ## Detail\n\n    Note [Back](#same).\n",
            ),
            ("two.md", "# Same\n\n[Note heading](one.md#detail)\n"),
        ]);
        for toc in [false, true] {
            let options = PdfOptions {
                toc,
                ..PdfOptions::default()
            };
            for settings in [PdfASettings::OFF, PdfASettings::a2b_strict()] {
                let render = |emit| {
                    let plan =
                        prepare_configured(&book, book_pdf_document(&book), &options, settings)
                            .unwrap();
                    render_plan_with(plan, &options, settings, emit).unwrap()
                };
                assert_eq!(
                    render(PdfEmitOptions::default()),
                    render(PdfEmitOptions::monolithic())
                );
            }
        }
    }

    #[test]
    fn bare_chapter_links_get_real_landings_without_renaming_source_anchors() {
        let book = book(&[
            (
                "one.md",
                "# One\n\n[chapter](two.md) [detail](two.md#details)",
            ),
            (
                "two.md",
                "Leading prose.\n\n## Details\n\n[local](#details)",
            ),
        ]);
        let mut plan = prepare(&book, book_pdf_document(&book), &PdfOptions::default()).unwrap();
        let mut targets = Vec::new();
        walk_links(&mut plan.document.blocks, &mut |dest| {
            if let Some(target) = plan.targets.get(dest) {
                targets.push(target.clone());
            }
        });
        assert_eq!(
            targets,
            vec![
                Some(Target::Chapter(2)),
                Some(Target::Heading(1)),
                Some(Target::Heading(1))
            ]
        );
        assert_eq!(
            plan.document
                .blocks
                .iter()
                .filter(|block| matches!(block, Block::Heading { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn unknown_fragment_never_falls_back_to_another_chapters_heading() {
        let book = book(&[
            ("one.md", "# Hidden"),
            ("two.md", "# Other\n\n[missing](#hidden)"),
        ]);
        let mut plan = prepare(&book, book_pdf_document(&book), &PdfOptions::default()).unwrap();
        assert_eq!(resolved(&mut plan), vec![None]);
    }

    #[test]
    fn paths_fragments_queries_and_external_urls_are_classified_separately() {
        let known = crate::book::ChapterLinkIndex::new(BTreeMap::from([
            ("guide/start.md".into(), 0),
            ("space name.md".into(), 1),
        ]));
        assert_eq!(
            local_target(
                0,
                "guide/start.md",
                "../space%20name.md?edition=2#%61lpha",
                &known
            ),
            Some(LocalTarget::Fragment(1, "alpha".into()))
        );
        assert_eq!(
            local_target(0, "guide/start.md", "?edition=2#alpha", &known),
            Some(LocalTarget::Fragment(0, "alpha".into()))
        );
        for url in ["#bad%", "#bad%GG", "#bad%00", "#%FF"] {
            assert_eq!(
                local_target(0, "guide/start.md", url, &known),
                Some(LocalTarget::Unresolved)
            );
        }
        for url in [
            "https://example.org/#alpha",
            "//example.org/page",
            "../../escape.md",
            "missing.md#alpha",
        ] {
            assert_eq!(local_target(0, "guide/start.md", url, &known), None);
        }
        assert_eq!(decode_fragment("%2561lpha"), Some("%61lpha".into()));
    }

    #[test]
    fn external_only_books_preserve_the_exact_original_assembly() {
        let book = book(&[
            ("one.md", "Prose [external](https://example.org)."),
            ("two.md", "Other prose."),
        ]);
        let document = book_pdf_document(&book);
        let plan = prepare(&book, document.clone(), &PdfOptions::default()).unwrap();
        assert_eq!(plan.document, document);
        assert!(plan.targets.is_empty());
    }

    #[test]
    fn literal_suffix_collisions_use_the_existing_heading_id_algorithm() {
        let book = book(&[(
            "one.md",
            "# A\n\n# A-2\n\n# A\n\n[a](#a) [literal](#a-2) [duplicate](#a-3)",
        )]);
        let mut plan = prepare(&book, book_pdf_document(&book), &PdfOptions::default()).unwrap();
        assert_eq!(resolved(&mut plan), vec![Some(0), Some(1), Some(2)]);
    }
}
