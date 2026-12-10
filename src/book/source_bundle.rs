//! In-memory book transclusion over an explicit, immutable host source set.
//! Include syntax and selectors remain owned by the shared expansion engine.

use std::cell::Cell;
use std::collections::BTreeMap;

use super::{BookInput, BookRenderer, MAX_CHAPTERS, MAX_SOURCE_BYTES, paths};
use crate::book::BookParseOptions;
use crate::book::source_locations::{SourceMap, SourceMapBudget};
use crate::transclude::{ResolvedSource, expand_mapped_sources, has_includes};
use crate::{RenderError, Result};

const MAX_BOOK_RESOLUTIONS: usize = 4096;

impl BookRenderer {
    // Crate-internal transactions for BookWorkspace. Keep expansion policy in
    // this module instead of building a second include resolver in the editor.
    pub(crate) fn prepare_workspace_sources(
        chapters: &[BookInput],
        resources: &[BookInput],
        profile: Option<crate::Profile>,
    ) -> Result<(Vec<BookInput>, usize, Vec<SourceMap>)> {
        prepare_with_profile(
            chapters,
            resources,
            MAX_SOURCE_BYTES,
            MAX_BOOK_RESOLUTIONS,
            profile,
        )
    }

    pub(crate) fn from_workspace_sources(
        expanded: &[BookInput],
        source_length: usize,
        options: BookParseOptions,
        maps: &[SourceMap],
    ) -> Result<Self> {
        let mut renderer = Self::new_with_options(expanded, options)?;
        renderer.source_diagnostics = renderer.source_diagnostics.with_source_maps(maps)?;
        renderer.source_length = source_length;
        Ok(renderer)
    }

    pub(crate) fn commit_workspace_sources(
        &mut self,
        replacements: Vec<Option<crate::book::BookChapter>>,
        diagnostics: crate::book::BookSourceDiagnostics,
        source_length: usize,
    ) {
        debug_assert_eq!(replacements.len(), self.book.chapters.len());
        for (chapter, replacement) in self.book.chapters.iter_mut().zip(replacements) {
            if let Some(replacement) = replacement {
                *chapter = replacement;
            }
        }
        // The selected path set is unchanged. Canonicalization is idempotent
        // for retained chapters, and binds newly parsed links against ALL pages.
        paths::canonicalize(&mut self.book.chapters);
        self.source_diagnostics = diagnostics;
        self.source_length = source_length;
    }
    /// Expand an explicitly supplied source collection, then parse once.
    ///
    /// `chapters` fixes the reading order. `include_sources` supplies additional
    /// UTF-8 resources which may be included but never become chapters, spine
    /// items, or standalone site pages. Chapters may also include one another.
    /// No file, URL, or system path is opened; missing sources are errors.
    ///
    /// Includes resolve relative to the file containing the directive. Paths
    /// are literal (not percent-decoded URLs), case-sensitive, and confined to
    /// the logical book root. As in native transclusion, Markdown links and
    /// image URLs in inserted text retain the defining source's directory.
    /// Reference destinations use their definition's origin. Fragment-only
    /// anchors still address the containing chapter; code examples, labels,
    /// titles, and unrelated markup are not rewritten.
    ///
    /// The existing `new` constructor deliberately remains a parse-only API
    /// for already expanded source. `source_length()` counts the original
    /// chapter and include-source bytes once each, not the expanded copies.
    ///
    /// # Errors
    /// Rejects empty books, more than 4096 total sources, duplicate normalized
    /// keys, invalid paths/output names, missing includes, invalid selectors,
    /// cycles, or expansion depth over 16. The whole book shares limits of
    /// 4096 resolver calls and 64 MiB each for input text/paths, expanded
    /// chapter text/paths, and original source bytes plus bytes scanned for
    /// include selections. Closed line ranges scan through their last line.
    /// Named snippets scan the full source to check both markers are unique.
    pub fn from_sources(chapters: &[BookInput], include_sources: &[BookInput]) -> Result<Self> {
        Self::from_sources_with_profile(chapters, include_sources, None)
    }

    /// Expand, rebase included resource URLs, and parse with one authoring
    /// dialect. Literal-code protection and destination-token discovery use
    /// that same profile, so inline syntax across lines keeps its source origin.
    ///
    /// # Errors
    /// Same source/expansion/diagnostic limits as [`Self::from_sources`].
    pub fn from_sources_with_profile(
        chapters: &[BookInput],
        include_sources: &[BookInput],
        profile: Option<crate::Profile>,
    ) -> Result<Self> {
        Self::from_sources_with_options(
            chapters,
            include_sources,
            BookParseOptions {
                profile,
                smart_punctuation: false,
            },
        )
    }

    /// Expand includes before applying source-aware typography and deriving
    /// chapter titles and navigation. Original source ranges remain unchanged.
    ///
    /// # Errors
    /// Same bounded source/expansion admission as [`Self::from_sources`].
    pub fn from_sources_with_options(
        chapters: &[BookInput],
        include_sources: &[BookInput],
        options: BookParseOptions,
    ) -> Result<Self> {
        let (expanded, source_length, maps) = prepare_with_profile(
            chapters,
            include_sources,
            MAX_SOURCE_BYTES,
            MAX_BOOK_RESOLUTIONS,
            options.profile,
        )?;
        let mut renderer = Self::new_with_options(&expanded, options)?;
        renderer.source_diagnostics = renderer.source_diagnostics.with_source_maps(&maps)?;
        renderer.source_length = source_length;
        Ok(renderer)
    }
}

fn invalid(message: impl std::fmt::Display) -> RenderError {
    RenderError::InvalidInput(format!("book_sources: {message}"))
}

fn add(total: &mut usize, bytes: usize, limit: usize, label: &str) -> Result<()> {
    if bytes > limit.saturating_sub(*total) {
        return Err(invalid(format!("{label} exceeds the {limit}-byte limit")));
    }
    *total += bytes;
    Ok(())
}

#[cfg(test)]
fn prepare(
    chapters: &[BookInput],
    include_sources: &[BookInput],
    max_bytes: usize,
    max_resolutions: usize,
) -> Result<(Vec<BookInput>, usize)> {
    prepare_with_profile(chapters, include_sources, max_bytes, max_resolutions, None)
        .map(|(sources, bytes, _)| (sources, bytes))
}

fn prepare_with_profile(
    chapters: &[BookInput],
    include_sources: &[BookInput],
    max_bytes: usize,
    max_resolutions: usize,
    profile: Option<crate::Profile>,
) -> Result<(Vec<BookInput>, usize, Vec<SourceMap>)> {
    if chapters.is_empty()
        || chapters.len() > MAX_CHAPTERS
        || include_sources.len() > MAX_CHAPTERS.saturating_sub(chapters.len())
    {
        return Err(invalid(
            "expected at least one chapter and at most 4096 total sources",
        ));
    }
    // Admit every source before allocating canonical keys or expanding anything.
    let mut input_bytes = 0usize;
    let mut source_length = 0usize;
    for input in chapters.iter().chain(include_sources) {
        add(
            &mut input_bytes,
            input.path.len(),
            max_bytes,
            "source text and paths",
        )?;
        add(
            &mut input_bytes,
            input.source.len(),
            max_bytes,
            "source text and paths",
        )?;
        source_length += input.source.len(); // Bounded by input_bytes above.
    }
    // Only actual chapters need distinct output filenames. Include-only files
    // can have the same stem or flattened name without colliding at publication.
    let ordered = paths::input_paths(chapters)?;
    let mut files = BTreeMap::new();
    for input in chapters.iter().chain(include_sources) {
        let path = logical_path("", &input.path).map_err(invalid)?;
        if files.insert(path.clone(), &input.source).is_some() {
            return Err(invalid(format!(
                "duplicate normalized source path {path:?}"
            )));
        }
    }
    let resolutions = Cell::new(0usize);
    let mut scan_budget = max_bytes - source_length;
    let mut output_bytes = 0usize;
    let mut expanded = Vec::with_capacity(chapters.len());
    let mut maps = Vec::with_capacity(chapters.len());
    let mut map_budget = SourceMapBudget::default();
    for (input, path) in chapters.iter().zip(ordered) {
        add(
            &mut output_bytes,
            path.len(),
            max_bytes,
            "expanded chapter text and paths",
        )?;
        let remaining = max_bytes - output_bytes;
        let (source, map) = if has_includes(&input.source) {
            let resolve = |requested: &str, origin: &str| -> ResolvedSource<&String> {
                if resolutions.get() >= max_resolutions {
                    return Err(format!(
                        "book exceeds {max_resolutions} include resolutions"
                    ));
                }
                resolutions.set(resolutions.get() + 1);
                let origin = if origin == "<input>" {
                    path.as_str()
                } else {
                    origin
                };
                let parent = origin.rsplit_once('/').map_or("", |(parent, _)| parent);
                let key = logical_path(parent, requested)?;
                let Some(&content) = files.get(&key) else {
                    return Ok(None);
                };
                Ok(Some((content, key)))
            };
            let expanded = expand_mapped_sources(
                &input.source,
                &path,
                &resolve,
                remaining,
                profile,
                Some(&mut scan_budget),
            )
            .map_err(|error| invalid(format!("{path}: {error}")))?;
            crate::source_origins::rebase_destinations_mapped_with_profile(
                expanded,
                &path,
                |origin| Some(origin.to_owned()),
                remaining,
                profile,
            )
            .map_err(|error| invalid(format!("{path}: {error}")))?
        } else {
            if input.source.len() > remaining {
                return Err(invalid(
                    "expanded chapter text and paths exceed the book limit",
                ));
            }
            (
                input.source.clone(),
                SourceMap::identity(&path, input.source.len()),
            )
        };
        add(
            &mut output_bytes,
            source.len(),
            max_bytes,
            "expanded chapter text and paths",
        )?;
        expanded.push(BookInput { path, source });
        maps.push(map_budget.admit(map));
    }
    Ok((expanded, source_length, maps))
}

// Same literal-path policy as native book ingress. Percent signs and '#'
// belong to filenames here; selectors have already been removed by transclude.
fn logical_path(parent: &str, requested: &str) -> std::result::Result<String, String> {
    if requested.is_empty()
        || requested.starts_with(['/', '\\'])
        || requested.ends_with(['/', '\\'])
        || requested.contains(':')
        || requested.chars().any(char::is_control)
    {
        return Err(format!(
            "include_escape: expected a nonempty relative book path: {requested:?}"
        ));
    }
    let joined = if parent.is_empty() {
        requested.to_string()
    } else {
        format!("{parent}/{requested}")
    };
    paths::source_path(&joined)
        .ok_or_else(|| format!("include_escape: path leaves the selected book: {requested:?}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn file(path: &str, source: &str) -> BookInput {
        BookInput {
            path: path.to_string(),
            source: source.to_string(),
        }
    }

    #[test]
    fn nested_includes_use_their_own_origins_and_resources_are_not_chapters() {
        let chapters = [
            file(
                "guide/start.md",
                "# Manual\n\n{{#include ../parts/body.md}}\n",
            ),
            file("end.md", "# End\n"),
        ];
        let resources = [
            file("parts/body.md", "## Shared\n\n{{#include detail.md}}\n"),
            file("parts/detail.md", "Nested content.\n"),
        ];
        let (expanded, bytes) = prepare(&chapters, &resources, 4096, 64).unwrap();
        assert_eq!(
            expanded[0].source,
            "# Manual\n\n## Shared\n\nNested content.\n"
        );
        assert_eq!(expanded[1].path, "end.md");
        let renderer = BookRenderer::from_sources(&chapters, &resources).unwrap();
        assert_eq!(renderer.book().chapters.len(), 2);
        assert_eq!(renderer.source_length(), bytes);
        assert_eq!(
            bytes,
            chapters
                .iter()
                .chain(&resources)
                .map(|file| file.source.len())
                .sum::<usize>()
        );
        assert_eq!(
            renderer.book().chapters[0].doc,
            crate::parse_markdown(&expanded[0].source)
        );
        assert!(
            chapters[0].source.contains("{{#include"),
            "input source is never rewritten"
        );
    }

    #[test]
    fn selectors_and_fenced_examples_use_the_shared_transclusion_engine() {
        let chapters = [file(
            "book.md",
            "{{#include parts.md:chosen}}\n\n{{#include rows.txt:2:3}}\n\n```md\n{{#include missing.md}}\n```\n",
        )];
        let resources = [
            file(
                "parts.md",
                "<!-- ANCHOR: chosen -->\nSelected.\n<!-- ANCHOR_END: chosen -->\nIgnored.\n",
            ),
            file("rows.txt", "one\r\ntwo\r\nthree\r\nfour\r\n"),
        ];
        let (expanded, _) = prepare(&chapters, &resources, 4096, 64).unwrap();
        assert!(expanded[0].source.contains("Selected.\n"));
        assert!(!expanded[0].source.contains("Ignored."));
        assert!(expanded[0].source.contains("two\r\nthree\r\n"));
        assert!(
            expanded[0]
                .source
                .contains("```md\n{{#include missing.md}}\n```")
        );
    }

    #[test]
    fn source_paths_are_literal_case_sensitive_and_normalized_before_lookup() {
        assert_eq!(
            logical_path("guide", "../parts/a%20b#c.md").unwrap(),
            "parts/a%20b#c.md"
        );
        assert_eq!(
            logical_path("guide", "..\\parts\\x.md").unwrap(),
            "parts/x.md"
        );
        let chapters = [file("book.md", "{{#include \"a%20b#c.md\"}}\n")];
        let resources = [file("./a%20b#c.md", "Literal key\n")];
        assert_eq!(
            prepare(&chapters, &resources, 4096, 64).unwrap().0[0].source,
            "Literal key\n"
        );
        assert!(
            prepare(
                &[file("book.md", "{{#include A.md}}")],
                &[file("a.md", "wrong")],
                4096,
                64
            )
            .is_err()
        );
    }

    #[test]
    fn missing_cycles_and_root_escapes_are_errors_not_partial_books() {
        assert!(
            BookRenderer::from_sources(&[file("book.md", "{{#include missing.md}}")], &[]).is_err()
        );
        assert!(
            BookRenderer::from_sources(
                &[file("book.md", "{{#include a.md}}")],
                &[file("a.md", "{{#include book.md}}")]
            )
            .is_err()
        );
        for path in [
            "../outside.md",
            "/absolute.md",
            "\\absolute.md",
            "https://host/a.md",
            "C:\\x.md",
            "",
            "a\0.md",
        ] {
            assert!(logical_path("", path).is_err(), "accepted {path:?}");
        }
        assert!(
            BookRenderer::from_sources(
                &[file("book.md", "{{#include ../outside.md}}")],
                &[file("outside.md", "not authorized by an escaping path")]
            )
            .is_err()
        );
    }

    #[test]
    fn duplicate_source_keys_and_chapter_output_collisions_fail_before_expansion() {
        assert!(
            BookRenderer::from_sources(&[file("a.md", "# A")], &[file("./a.md", "# Other")])
                .is_err()
        );
        assert!(
            BookRenderer::from_sources(&[file("a/b.md", "# A"), file("a__b.md", "# B")], &[])
                .is_err()
        );
        // These resources are never emitted as standalone pages.
        assert!(
            BookRenderer::from_sources(
                &[file("book.md", "# Book")],
                &[file("a/b.md", "One"), file("a__b.md", "Two")]
            )
            .is_ok()
        );
        assert!(BookRenderer::from_sources(&[], &[file("a.md", "# A")]).is_err());
    }

    #[test]
    fn include_call_budget_is_shared_across_chapters_even_for_empty_resources() {
        let chapters = [
            file("a.md", "{{#include empty.md}}"),
            file("b.md", "{{#include empty.md}}"),
        ];
        let resources = [file("empty.md", "")];
        let error = prepare(&chapters, &resources, 4096, 1)
            .unwrap_err()
            .to_string();
        assert!(error.contains("include resolutions"), "{error}");
    }

    #[test]
    fn short_excerpt_reuse_charges_only_the_examined_prefix() {
        let resources = [file("large.txt", &format!("short\n{}", "x".repeat(100)))];
        let chapters = [file("book.md", &"{{#include large.txt:1}}\n".repeat(4))];
        let (expanded, _) = prepare(&chapters, &resources, 280, 64).unwrap();
        assert_eq!(expanded[0].source, "short\n".repeat(4));

        // A late line must pay for every preceding byte on every scan.
        let chapters = [file("book.md", &"{{#include large.txt:2}}\n".repeat(2))];
        let error = prepare(&chapters, &resources, 300, 64)
            .unwrap_err()
            .to_string();
        assert!(error.contains("include_scan_budget"), "{error}");
    }

    #[test]
    fn input_byte_budget_counts_paths_and_preserves_untouched_unicode() {
        assert!(prepare(&[file("a.md", "x")], &[], 4, 64).is_err());
        let chapters = [file("a.md", "{{#include empty.md}}\n".repeat(10).as_str())];
        assert!(prepare(&chapters, &[file("empty.md", "")], 64, 64).is_err());
        let (out, _) = prepare(&[file("a.md", "\u{feff}# A\r\n")], &[], 4096, 64).unwrap();
        assert_eq!(out[0].source, "\u{feff}# A\r\n");
    }

    #[test]
    fn expanded_book_budget_is_checked_before_appending_a_shared_fragment() {
        let path = format!("{}.md", "x".repeat(300));
        let chapters = [file(&path, "{{#include p.md}}\n{{#include p.md}}\n")];
        let resources = [file("p.md", &format!("{}\n", "x".repeat(50)))];
        let error = prepare(&chapters, &resources, 400, 64)
            .unwrap_err()
            .to_string();
        // The transcluder refuses in `append` before the second copy lands.
        assert!(error.contains("include_size"), "{error}");
    }

    #[test]
    fn rebased_destination_growth_counts_toward_the_expanded_book_budget() {
        let chapters = [file(
            "a/b/c/d/e/f/g/h/root.md",
            "{{#include ../../../../../../../../parts.md}}\n",
        )];
        let resources = [file("parts.md", &"![x](image.svg)\n".repeat(100))];
        let error = prepare(&chapters, &resources, 4096, 64)
            .unwrap_err()
            .to_string();
        assert!(error.contains("include_output_budget"), "{error}");
        let (expanded, _) = prepare(&chapters, &resources, 8192, 64).unwrap();
        assert!(
            expanded[0]
                .source
                .contains("../../../../../../../../image.svg")
        );
    }

    #[test]
    fn expansion_matches_preexpanded_rendering_and_keeps_parse_only_constructor() {
        let raw = [file("book.md", "# Book\n\n{{#include part.md}}\n")];
        let renderer =
            BookRenderer::from_sources(&raw, &[file("part.md", "A shared paragraph.\n")]).unwrap();
        let plain =
            BookRenderer::new(&[file("book.md", "# Book\n\nA shared paragraph.\n")]).unwrap();
        assert_eq!(
            renderer.render_site().unwrap(),
            plain.render_site().unwrap()
        );
        assert_eq!(
            renderer.render_epub().unwrap(),
            plain.render_epub().unwrap()
        );
        assert_eq!(renderer.render_pdf().unwrap(), plain.render_pdf().unwrap());
        let literal = BookRenderer::new(&raw).unwrap();
        assert_ne!(
            literal.book().chapters[0].doc,
            renderer.book().chapters[0].doc
        );
    }
}
