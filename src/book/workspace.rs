//! Transactional source revisions for a retained, parsed book.
//!
//! Text updates reuse the shared bounded expansion engine, compare the exact
//! resulting chapter text, and reparse changed chapters. An unchanged chapter
//! also refreshes when it depends on a changed heading alias, or when
//! previously discarded optional target spellings need a
//! different aggregate allowance. Whole-source-set transactions additionally
//! support chapter membership and reading-order changes.
//! Rendering options and authorized image/font bytes survive every revision.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;

use super::{
    BookChapter, BookChapterDiagnostics, BookInput, BookParseOptions, BookRenderer,
    BookSourceDiagnostics, first_heading_text, path_stem, paths,
};
use crate::parse;
use crate::wasm::WasmRenderOptions;
use crate::{RenderError, Result};

#[path = "workspace_source_set.rs"]
mod source_set;
pub use source_set::BookSourceSetUpdate;

const MAX_SOURCES: usize = 4096;
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;

/// A successfully committed source revision. Chapter indexes are zero-based,
/// strictly increasing, and refer to the current reading order. They identify
/// actual parser invocations, not guessed dependency invalidations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookSourceUpdate {
    pub revision: u32,
    pub source_length: usize,
    pub chapter_count: usize,
    pub changed_sources: usize,
    pub reparsed_chapters: Vec<usize>,
}

impl BookSourceUpdate {
    /// Reports returned by `update_sources` contain at most 4096 indexes, with no source text,
    /// paths, asset payloads, or renderer-controlled diagnostic strings.
    #[must_use]
    pub fn to_json(&self) -> String {
        use std::fmt::Write as _;
        let mut json = format!(
            "{{\"schema\":\"fmd-book-source-update-v1\",\"revision\":{},\"source_length\":{},\"chapter_count\":{},\"changed_sources\":{},\"reparsed_chapters\":[",
            self.revision, self.source_length, self.chapter_count, self.changed_sources,
        );
        for (index, chapter) in self.reparsed_chapters.iter().enumerate() {
            if index != 0 {
                json.push(',');
            }
            let _ = write!(json, "{chapter}");
        }
        json.push_str("]}");
        json
    }
}

/// An editable source capture around the ordinary book renderer.
///
/// Unlike `BookRenderer`, this opt-in type retains original source strings and,
/// for transcluding books, expanded chapter strings. There is no hidden global
/// cache, hash-based equality, filesystem lookup, or asynchronous runtime.
///
/// Read/render methods are available through `Deref<Target = BookRenderer>`.
/// Mutable access is limited to render options and images: replacing the inner
/// renderer would desynchronize its AST from the retained source capture.
#[derive(Debug, Clone)]
pub struct BookWorkspace {
    renderer: BookRenderer,
    chapters: Vec<BookInput>,
    resources: Vec<BookInput>,
    /// None preserves the parse-only constructor, including literal directives.
    expanded: Option<Vec<BookInput>>,
    /// Actual source-parser dialect, independent of legacy AST-only option edits.
    parse_profile: Option<crate::Profile>,
    revision: u32,
}

impl Deref for BookWorkspace {
    type Target = BookRenderer;

    fn deref(&self) -> &Self::Target {
        &self.renderer
    }
}

impl BookWorkspace {
    /// Capture and parse already-expanded sources, in reading order.
    ///
    /// # Errors
    /// Uses the ordinary renderer's path, count, collision and source budgets.
    pub fn new(chapters: &[BookInput]) -> Result<Self> {
        Self::new_with_profile(chapters, None)
    }

    /// Capture already-expanded source using the selected authoring dialect.
    ///
    /// # Errors
    /// Same source and diagnostic admission as [`Self::new`].
    pub fn new_with_profile(
        chapters: &[BookInput],
        profile: Option<crate::Profile>,
    ) -> Result<Self> {
        Self::new_with_options(
            chapters,
            BookParseOptions {
                profile,
                smart_punctuation: false,
            },
        )
    }

    /// Capture source with explicit typography and authoring-dialect choices.
    ///
    /// # Errors
    /// Same source admission as [`Self::new`].
    pub fn new_with_options(chapters: &[BookInput], options: BookParseOptions) -> Result<Self> {
        let renderer = BookRenderer::new_with_options(chapters, options)?;
        Ok(Self {
            renderer,
            chapters: capture(chapters)?,
            resources: Vec::new(),
            expanded: None,
            parse_profile: options.profile,
            revision: 0,
        })
    }

    /// Expand chapters against the immutable selected source set, then parse
    /// once. Include-only resources never become chapters. The constructor and
    /// every edit use the exact same selectors, cycle checks and whole-book
    /// expansion/copy/resolver limits as `BookRenderer::from_sources`.
    ///
    /// # Errors
    /// Rejects invalid source sets and any include-expansion or parsing ingress
    /// failure. No partially initialized workspace escapes.
    pub fn from_sources(chapters: &[BookInput], resources: &[BookInput]) -> Result<Self> {
        Self::from_sources_with_profile(chapters, resources, None)
    }

    /// Capture, expand and parse one source collection in the selected dialect.
    ///
    /// # Errors
    /// Same atomic source/expansion admission as [`Self::from_sources`].
    pub fn from_sources_with_profile(
        chapters: &[BookInput],
        resources: &[BookInput],
        profile: Option<crate::Profile>,
    ) -> Result<Self> {
        Self::from_sources_with_options(
            chapters,
            resources,
            BookParseOptions {
                profile,
                smart_punctuation: false,
            },
        )
    }

    /// Expand and retain a source collection with source-aware typography.
    ///
    /// # Errors
    /// Same atomic source/expansion admission as [`Self::from_sources`].
    pub fn from_sources_with_options(
        chapters: &[BookInput],
        resources: &[BookInput],
        options: BookParseOptions,
    ) -> Result<Self> {
        let (expanded, source_length, maps) =
            BookRenderer::prepare_workspace_sources(chapters, resources, options.profile)?;
        let renderer =
            BookRenderer::from_workspace_sources(&expanded, source_length, options, &maps)?;
        Ok(Self {
            renderer,
            chapters: capture(chapters)?,
            resources: capture(resources)?,
            expanded: Some(expanded),
            parse_profile: options.profile,
            revision: 0,
        })
    }

    /// Monotonic committed source revision. Exact no-op batches do not advance
    /// it. Asset/presentation changes are independent of this source revision.
    #[must_use]
    pub const fn source_revision(&self) -> u32 {
        self.revision
    }

    /// Change presentation without invalidating the captured source or AST.
    /// For authoring dialects use [`Self::set_authoring_profile`], which parses
    /// the retained source instead of applying an AST compatibility transform.
    pub fn options_mut(&mut self) -> &mut WasmRenderOptions {
        self.renderer.options_mut()
    }

    /// Atomically change the source dialect while retaining source identity,
    /// reading order, metadata, and host assets. Repeated exports do no parser
    /// work; selecting the same effective dialect preserves cached ASTs.
    /// `None` and `GfmPlus` share the historical extension-enabled parser.
    ///
    /// A dialect change re-expands captured includes under the new literal-code
    /// rules, rebases actual resource tokens, then builds ASTs and diagnostics
    /// together. The source revision does not advance because source bytes have
    /// not changed. No host I/O or image/font payload cloning occurs.
    ///
    /// # Errors
    /// Include, source-budget or diagnostic-budget failures preserve the entire
    /// previous usable renderer, profile and source capture.
    pub fn set_authoring_profile(&mut self, profile: Option<crate::Profile>) -> Result<()> {
        self.set_parse_options(BookParseOptions {
            profile,
            ..self.renderer.parse_options()
        })
    }

    /// Atomically reparse retained source to enable or disable smart punctuation.
    /// Escapes, character references, titles and cross-chapter targets are
    /// recovered from source; rendering never applies a lossy AST-only shortcut.
    /// Source revisions and host resources remain unchanged.
    ///
    /// # Errors
    /// Same atomic source/expansion admission as [`Self::set_authoring_profile`].
    pub fn set_smart_punctuation(&mut self, enabled: bool) -> Result<()> {
        self.set_parse_options(BookParseOptions {
            smart_punctuation: enabled,
            ..self.renderer.parse_options()
        })
    }

    /// Change source parsing choices together in one atomic rebuild.
    ///
    /// # Errors
    /// Same atomic source/expansion admission as [`Self::set_authoring_profile`].
    pub fn set_parse_options(&mut self, options: BookParseOptions) -> Result<()> {
        let profile = options.profile;
        let commonmark = |value| value == Some(crate::Profile::CommonMarkGfm);
        if commonmark(profile) == commonmark(self.parse_profile)
            && options.smart_punctuation == self.renderer.parse_options().smart_punctuation
        {
            self.renderer.set_equivalent_parse_options(options);
            self.parse_profile = profile;
            return Ok(());
        }
        let (expanded, mut renderer) = if self.expanded.is_some() {
            let (expanded, source_length, maps) =
                BookRenderer::prepare_workspace_sources(&self.chapters, &self.resources, profile)?;
            let renderer =
                BookRenderer::from_workspace_sources(&expanded, source_length, options, &maps)?;
            (Some(expanded), renderer)
        } else {
            (
                None,
                BookRenderer::new_with_options(&self.chapters, options)?,
            )
        };
        // All fallible work is finished. Preserve host resources by moving the
        // complete options object, then publish the newly parsed dialect.
        std::mem::swap(self.renderer.options_mut(), renderer.options_mut());
        renderer.set_equivalent_parse_options(options);
        self.renderer = renderer;
        self.expanded = expanded;
        self.parse_profile = profile;
        Ok(())
    }

    /// Delegate atomic image admission to the ordinary renderer.
    ///
    /// # Errors
    /// Same image key/count/byte validation as `BookRenderer::set_image`.
    pub fn set_image(&mut self, destination: &str, bytes: Vec<u8>) -> Result<()> {
        self.renderer.set_image(destination, bytes)
    }

    /// Replace one or more existing chapter/include sources as one transaction.
    /// Paths identify existing captures. Use `replace_sources_at_revision` to
    /// add, remove, rename or reorder sources. Duplicate normalized paths are
    /// rejected, never last-write-wins.
    ///
    /// Every requested source and the projected complete source budget is
    /// validated before copying. Include expansion finishes before any parsing.
    /// Exact expanded-text equality normally skips parsing, including edits to
    /// unused resources or unselected snippets. An unchanged chapter with
    /// previously exhausted optional target metadata is reparsed only when its
    /// available allowance changes; the receipt counts that parser invocation.
    /// Changed ASTs and their full-book link bindings publish together; other
    /// AST allocations and all render options/assets are retained.
    /// With smart punctuation enabled, an actual source edit reparses the
    /// complete bounded book so every cross-chapter fragment retains its
    /// authored target through heading-ID changes. Exact source no-ops still
    /// reuse the entire capture; receipts report every actual reparse.
    ///
    /// # Errors
    /// Rejects empty/oversized batches, unknown or duplicate paths, source or
    /// expansion budget violations, missing/cyclic includes, and revision
    /// exhaustion. All failures leave the previous source capture, AST, revision,
    /// metadata and assets intact, so the last successful book remains usable.
    pub fn update_sources(&mut self, updates: &[BookInput]) -> Result<BookSourceUpdate> {
        self.update_with_limit(updates, MAX_SOURCE_BYTES)
    }

    /// Replace source only when the caller still owns the expected revision.
    /// This check happens before update admission, copying, expansion or parsing.
    /// A stale no-op batch is rejected as well: equality is not permission to
    /// publish an operation prepared against another source capture.
    ///
    /// # Errors
    /// Rejects a stale revision, or any error from [`Self::update_sources`].
    pub fn update_sources_at_revision(
        &mut self,
        updates: &[BookInput],
        expected_revision: u32,
    ) -> Result<BookSourceUpdate> {
        if expected_revision != self.revision {
            return Err(invalid(
                "stale source revision; refresh the source capture before editing",
            ));
        }
        self.update_sources(updates)
    }

    fn update_with_limit(
        &mut self,
        updates: &[BookInput],
        limit: usize,
    ) -> Result<BookSourceUpdate> {
        if updates.is_empty() || updates.len() > MAX_SOURCES {
            return Err(invalid("expected 1..=4096 source replacements"));
        }
        let mut batch_bytes = 0usize;
        for update in updates {
            add_bytes(&mut batch_bytes, update.path.len(), limit)?;
            add_bytes(&mut batch_bytes, update.source.len(), limit)?;
        }
        let known: BTreeMap<_, _> = self
            .chapters
            .iter()
            .chain(&self.resources)
            .enumerate()
            .map(|(index, input)| (input.path.as_str(), index))
            .collect();
        let mut seen = BTreeSet::new();
        let mut changes = Vec::new();
        let mut removed = 0usize;
        let mut added = 0usize;
        let mut current_bytes = 0usize;
        for input in self.chapters.iter().chain(&self.resources) {
            add_bytes(&mut current_bytes, input.path.len(), MAX_SOURCE_BYTES)?;
            add_bytes(&mut current_bytes, input.source.len(), MAX_SOURCE_BYTES)?;
        }
        for update in updates {
            let path = paths::source_path(&update.path)
                .ok_or_else(|| invalid("invalid source replacement path"))?;
            if !seen.insert(path.clone()) {
                return Err(invalid("duplicate normalized source replacement path"));
            }
            let &index = known
                .get(path.as_str())
                .ok_or_else(|| invalid("source replacement path is not in this book capture"))?;
            let original = if index < self.chapters.len() {
                &self.chapters[index]
            } else {
                &self.resources[index - self.chapters.len()]
            };
            if original.source != update.source {
                removed += original.source.len();
                added += update.source.len();
                changes.push((index, update.source.as_str()));
            }
        }
        // Compute the final budget, not order-sensitive intermediate totals:
        // shrinking one source may make room for another in the same batch.
        let projected = current_bytes - removed;
        if added > limit.saturating_sub(projected) || projected > limit {
            return Err(invalid(
                "complete source text and paths exceed the source byte limit",
            ));
        }
        if changes.is_empty() {
            return Ok(self.report(0, Vec::new()));
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("source revision exhausted; create a new workspace"))?;
        let source_length = self.renderer.source_length() - removed + added;
        let mut chapters = self.chapters.clone();
        let mut resources = self.resources.clone();
        for &(index, source) in &changes {
            let target = if index < chapters.len() {
                &mut chapters[index]
            } else {
                &mut resources[index - chapters.len()]
            };
            source.clone_into(&mut target.source);
        }
        let (expanded, maps) = if self.expanded.is_some() {
            let (expanded, _, maps) =
                BookRenderer::prepare_workspace_sources(&chapters, &resources, self.parse_profile)?;
            (Some(expanded), Some(maps))
        } else {
            (None, None)
        };
        let next = expanded.as_deref().unwrap_or(&chapters);
        if self.renderer.parse_options().smart_punctuation {
            // Reparse the complete bounded book from authored destinations.
            // A changed heading may take another chapter's old target spelling;
            // a retained canonical URL alone cannot preserve that ownership.
            let mut renderer = match maps {
                Some(ref maps) => BookRenderer::from_workspace_sources(
                    next,
                    source_length,
                    self.renderer.parse_options(),
                    maps,
                )?,
                None => BookRenderer::new_with_options(next, self.renderer.parse_options())?,
            };
            let report = BookSourceUpdate {
                revision,
                source_length,
                chapter_count: chapters.len(),
                changed_sources: changes.len(),
                reparsed_chapters: (0..chapters.len()).collect(),
            };
            std::mem::swap(self.renderer.options_mut(), renderer.options_mut());
            self.renderer = renderer;
            self.chapters = chapters;
            self.resources = resources;
            self.expanded = expanded;
            self.revision = revision;
            return Ok(report);
        }
        let previous = self.expanded.as_deref().unwrap_or(&self.chapters);
        let mut replacements = Vec::with_capacity(chapters.len());
        let mut diagnostics = Vec::with_capacity(chapters.len());
        let mut link_sources = Vec::with_capacity(chapters.len());
        let mut link_metadata_units = 0usize;
        let mut parsed_destination_bytes = 0usize;
        let mut reparsed = Vec::new();
        let mut changed_aliases = BTreeMap::new();
        for (index, (new, old)) in next.iter().zip(previous).enumerate() {
            let previous_sources = self
                .renderer
                .source_diagnostics()
                .link_sources()
                .chapter(index);
            if new.source == old.source
                && !previous_sources.needs_parsed_destination_refresh(parsed_destination_bytes)
            {
                replacements.push(None);
                diagnostics.push(self.renderer.source_diagnostics().chapters()[index].clone());
                link_sources.push(previous_sources.clone());
            } else {
                let (chapter, report, sources) = parse_chapter(
                    new,
                    &self.renderer.book().chapters[index],
                    self.parse_profile,
                );
                if new.source != old.source {
                    let changed = changed_heading_aliases(
                        &self.renderer.book().chapters[index].doc,
                        &chapter.doc,
                    );
                    if !changed.is_empty() {
                        changed_aliases.insert(chapter.path.clone(), changed);
                    }
                }
                replacements.push(Some(chapter));
                diagnostics.push(report);
                link_sources.push(sources);
                reparsed.push(index);
            }
            if let Some(sources) = link_sources.last_mut() {
                sources.admit_metadata(&mut link_metadata_units, &mut parsed_destination_bytes);
            }
        }
        // A retained link may already contain yesterday's canonical fragment.
        // Once the target's compatibility aliases change, only its authored
        // spelling can distinguish an alias from a link to the exact old ID.
        if !changed_aliases.is_empty() {
            let known: BTreeSet<_> = next.iter().map(|input| input.path.as_str()).collect();
            for (index, (input, replacement)) in next.iter().zip(&mut replacements).enumerate() {
                if replacement.is_some() {
                    continue;
                }
                let sources = self
                    .renderer
                    .source_diagnostics()
                    .link_sources()
                    .chapter(index);
                if sources.may_reference(|dest| {
                    let Some((_, fragment)) = dest.trim().split_once('#') else {
                        return false;
                    };
                    let Some((path, _)) =
                        paths::chapter_destination(&input.path, dest, |path| known.contains(path))
                    else {
                        return false;
                    };
                    changed_aliases.get(&path).is_some_and(|aliases| {
                        crate::anchors::decode_fragment(fragment)
                            .is_some_and(|alias| aliases.contains(&alias))
                    })
                }) {
                    *replacement = Some(
                        parse_chapter(
                            input,
                            &self.renderer.book().chapters[index],
                            self.parse_profile,
                        )
                        .0,
                    );
                    reparsed.push(index);
                }
            }
            reparsed.sort_unstable();
        }
        // Admit the complete report before publishing either AST or source.
        // Refused diagnostics must leave the previous usable revision intact.
        let diagnostics = BookSourceDiagnostics::new_with_link_sources(diagnostics, link_sources)?;
        let diagnostics = match maps {
            Some(maps) => diagnostics.with_source_maps(&maps)?,
            None => diagnostics,
        };
        let report = BookSourceUpdate {
            revision,
            source_length,
            chapter_count: chapters.len(),
            changed_sources: changes.len(),
            reparsed_chapters: reparsed,
        };
        // No fallible operation follows publication. Keep the original options
        // and asset vectors, rather than cloning large image/font payloads.
        self.renderer
            .commit_workspace_sources(replacements, diagnostics, source_length);
        self.chapters = chapters;
        self.resources = resources;
        self.expanded = expanded;
        self.revision = revision;
        Ok(report)
    }

    fn report(&self, changed_sources: usize, reparsed_chapters: Vec<usize>) -> BookSourceUpdate {
        BookSourceUpdate {
            revision: self.revision,
            source_length: self.renderer.source_length(),
            chapter_count: self.chapters.len(),
            changed_sources,
            reparsed_chapters,
        }
    }
}

fn invalid(message: &str) -> RenderError {
    RenderError::InvalidInput(format!("book_update: {message}"))
}

fn add_bytes(total: &mut usize, bytes: usize, limit: usize) -> Result<()> {
    if bytes > limit.saturating_sub(*total) {
        return Err(invalid(
            "source text and paths exceed the source byte limit",
        ));
    }
    *total += bytes;
    Ok(())
}

fn capture(inputs: &[BookInput]) -> Result<Vec<BookInput>> {
    inputs
        .iter()
        .map(|input| {
            let path = paths::source_path(&input.path)
                .ok_or_else(|| invalid("invalid captured source path"))?;
            Ok(BookInput {
                path,
                source: input.source.clone(),
            })
        })
        .collect()
}

/// An exact canonical ID may be reassigned to a different heading. Remember
/// which *authored* aliases lost or changed their former binding.
fn changed_heading_aliases(before: &crate::Document, after: &crate::Document) -> BTreeSet<String> {
    let old = crate::anchors::heading_aliases(before);
    if old.entries().next().is_none() {
        return BTreeSet::new();
    }
    let new = crate::anchors::heading_aliases(after);
    old.entries()
        .filter(|(alias, canonical)| new.resolve_alias(alias) != Some(*canonical))
        .map(|(alias, _)| alias.to_owned())
        .collect()
}

fn parse_chapter(
    input: &BookInput,
    previous: &BookChapter,
    profile: Option<crate::Profile>,
) -> (
    BookChapter,
    BookChapterDiagnostics,
    super::validation::link_sources::ChapterLinkSources,
) {
    let (frontmatter, _) = parse::split_frontmatter(&input.source);
    let (doc, diagnostics, sources) =
        super::diagnostics::parse_chapter(input, &previous.path, profile);
    let title = frontmatter
        .as_ref()
        .and_then(|value| value.title.clone())
        .or_else(|| first_heading_text(&doc))
        .unwrap_or_else(|| path_stem(&previous.path));
    (
        BookChapter {
            path: previous.path.clone(),
            out_name: previous.out_name.clone(),
            title,
            frontmatter,
            doc,
        },
        diagnostics,
        sources,
    )
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
