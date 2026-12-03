//! Exact source tokens for destinations recognized by the normal parser.
//!
//! Tracking is opt-in. The ordinary AST stays unchanged; borrowed source slices
//! and the parser's explicitly copied text retain byte coordinates only while
//! this collector is active. There is no second Markdown grammar or source-text
//! search, so equal-looking links in different includes keep distinct origins.

use super::inline_sources::InlineSourceCapture;
use super::*;
use crate::span::ProvenanceRelation;
use std::collections::BTreeMap;

// A sorted physical-terminator index uses at most 4 MiB on 64-bit targets.
// Refusing optional reading capture does not restrict the canonical parser.
const MAX_READING_LINE_BREAKS: usize = 262_144;

/// Readable source ownership captured by the canonical parser in the same pass
/// as its spanned AST. Failure to retain bounded metadata never changes parsing.
pub(crate) fn inline_source_capture(
    src: &str,
    profile: Option<crate::Profile>,
) -> (SpannedDocument, Option<Vec<InlineSourceAtom>>) {
    let source = normalized::NormalizedSource::new(src);
    let (document, _, atoms) = parse_document_spanned_inner_captured(
        source.as_str(),
        &mut ParseProfiler::disabled().with_profile(profile),
        false,
        true,
    );
    let atoms = atoms.and_then(|atoms| {
        let mut restored = InlineSourceCapture::new();
        for mut atom in atoms {
            for span in &mut atom.ranges {
                let range = source.original_range(span.start..span.end);
                *span = SourceSpan::new(range.start, range.end);
            }
            atom.end = source.original_range(atom.end..atom.end).end;
            if atom.relation == ProvenanceRelation::Literal {
                let raw: String = atom
                    .ranges
                    .iter()
                    .filter_map(|span| span.slice(src))
                    .collect();
                if raw != atom.text {
                    // NUL and logical-line normalization are atomic, while
                    // adjacent unchanged text keeps its byte-for-byte mapping.
                    if atom.kind == InlineSourceKind::Text
                        && atom.ranges.len() == 1
                        && raw
                            .replace('\0', "\u{fffd}")
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            == atom.text
                    {
                        let base = atom.ranges[0].start;
                        let mut start = 0;
                        let mut chars = raw.char_indices().peekable();
                        while let Some((index, ch)) = chars.next() {
                            if ch != '\0' && ch != '\r' {
                                continue;
                            }
                            if start < index {
                                restored.push(
                                    InlineSourceAtom {
                                        kind: InlineSourceKind::Text,
                                        text: raw[start..index].to_string(),
                                        ranges: vec![SourceSpan::new(base + start, base + index)],
                                        relation: ProvenanceRelation::Literal,
                                        end: base + index,
                                    },
                                    true,
                                );
                            }
                            let mut end = index + 1;
                            if ch == '\r' && chars.peek().is_some_and(|(_, ch)| *ch == '\n') {
                                let _ = chars.next();
                                end += 1;
                            }
                            let decoded = if ch == '\0' { "\u{fffd}" } else { "\n" };
                            restored.push(
                                InlineSourceAtom {
                                    kind: InlineSourceKind::Text,
                                    text: decoded.to_string(),
                                    ranges: vec![SourceSpan::new(base + index, base + end)],
                                    relation: ProvenanceRelation::DecodedText {
                                        source: raw[index..end].to_string(),
                                        decoded: decoded.to_string(),
                                    },
                                    end: base + end,
                                },
                                false,
                            );
                            start = end;
                        }
                        if start < raw.len() {
                            restored.push(
                                InlineSourceAtom {
                                    kind: InlineSourceKind::Text,
                                    text: raw[start..].to_string(),
                                    ranges: vec![SourceSpan::new(base + start, base + raw.len())],
                                    relation: ProvenanceRelation::Literal,
                                    end: atom.end,
                                },
                                true,
                            );
                        } else if let Some(last) = restored.atoms.last_mut() {
                            last.end = atom.end;
                        }
                        continue;
                    }
                    atom.relation = ProvenanceRelation::DecodedText {
                        source: raw,
                        decoded: atom.text.clone(),
                    };
                }
            }
            // Do not coalesce across AST boundaries after delimiter resolution.
            restored.push(atom, false);
        }
        (!restored.exhausted).then_some(restored.atoms)
    });
    (source.restore_spanned(document), atoms)
}

/// One exact destination token in the source passed to [`super::destination_spans`].
/// A token can supply an inline link, image or reference definition; its source
/// range alone does not establish which semantic nodes use that destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationSpan {
    /// The complete source token, including angle delimiters when present.
    pub range: Range<usize>,
    /// The parser-decoded destination, without a title or angle delimiters.
    pub dest: String,
}

impl DestinationSpan {
    /// Return the original UTF-8 byte range after the first decoded `#`, without
    /// an angle token's closing `>`. The separator's original spelling and every
    /// path/query byte stay outside this range, including `\#`, `&#35;` and
    /// `&num;`. Percent escapes are URI data and are not decoded here.
    ///
    /// Uses the normal parser's escape and character-reference decoder. Returns
    /// `None` for invalid/stale token bounds, a decoded value different from
    /// `dest`, or a destination without a fragment separator. This checks token
    /// spelling, not its semantic role or the caller's source revision identity.
    #[must_use]
    pub fn fragment_range(&self, source: &str) -> Option<Range<usize>> {
        let raw = source.get(self.range.clone())?;
        let (body, start, end) = if raw.starts_with('<') {
            (
                raw.strip_prefix('<')?.strip_suffix('>')?,
                self.range.start + 1,
                self.range.end - 1,
            )
        } else {
            (raw, self.range.start, self.range.end)
        };
        let chars: Vec<_> = body.chars().collect();
        let mut decoded = String::with_capacity(body.len());
        let mut index = 0;
        let mut byte_offset = 0;
        let mut fragment = None;
        while index < chars.len() {
            let previous = index;
            let hash = match chars[index] {
                '\\' if chars.get(index + 1).is_some_and(|&ch| is_ascii_punct(ch)) => {
                    let ch = chars[index + 1];
                    decoded.push(ch);
                    index += 2;
                    ch == '#'
                }
                '&' => {
                    if let Some((text, next)) = parse_character_reference(&chars, index) {
                        // No current multi-scalar entity contains '#'. Refuse a
                        // future mixed expansion rather than invent its suffix.
                        if text.contains('#') && text != "#" {
                            return None;
                        }
                        let hash = text == "#";
                        decoded.push_str(&text);
                        index = next;
                        hash
                    } else {
                        decoded.push('&');
                        index += 1;
                        false
                    }
                }
                ch => {
                    decoded.push(if ch == '\0' { '\u{fffd}' } else { ch });
                    index += 1;
                    ch == '#'
                }
            };
            byte_offset += chars[previous..index]
                .iter()
                .map(|ch| ch.len_utf8())
                .sum::<usize>();
            if fragment.is_none() && hash {
                fragment = Some(start + byte_offset);
            }
        }
        (decoded == self.dest)
            .then_some(fragment)
            .flatten()
            .map(|start| start..end)
    }
}

pub(crate) fn destination_spans(source: &str) -> Vec<DestinationSpan> {
    destination_spans_with_profile(source, None)
}

pub(crate) fn destination_spans_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<DestinationSpan> {
    if !source.contains('[') {
        return Vec::new();
    }
    tracked_destinations(source, DestinationCollection::Markdown, profile)
        .into_iter()
        .filter(|span| span.syntax == DestinationSyntax::Markdown)
        .map(|span| span.token)
        .collect()
}

pub(crate) fn reference_label_spans(source: &str) -> Vec<ReferenceLabelSpan> {
    reference_label_spans_with_profile(source, None)
}

pub(crate) fn reference_label_spans_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<ReferenceLabelSpan> {
    if !source.contains('[') {
        return Vec::new();
    }
    let normalized = normalized::NormalizedSource::new(source);
    let source = normalized.as_str();
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    let mut tracker = DestinationTracker::new(source);
    tracker.labels = Some(Vec::new());
    profiler.destinations = Some(tracker);
    let _document = parse_document_inner(source, &mut profiler);
    let mut labels = profiler
        .destinations
        .and_then(|tracker| tracker.labels)
        .unwrap_or_default();
    labels.sort_by(|left, right| {
        let location =
            |span: &ReferenceLabelSpan| span.label.as_ref().map(|range| (range.start, range.end));
        (location(left), left.form, &left.key).cmp(&(location(right), right.form, &right.key))
    });
    // Metadata walks can revisit the same accepted definition. Unknown ranges
    // remain represented: even one is enough to prevent an incomplete edit.
    labels.dedup();
    for label in &mut labels {
        label.label = label
            .label
            .take()
            .map(|range| normalized.original_range(range));
        label.replacement = label
            .replacement
            .take()
            .map(|range| normalized.original_range(range));
    }
    labels
}

/// Internal source edits need the token's syntax, while the public Markdown
/// destination API deliberately retains its existing recognition contract.
pub(crate) struct SourceDestination {
    pub token: DestinationSpan,
    pub syntax: DestinationSyntax,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DestinationSyntax {
    Markdown,
    HtmlAttribute,
    HtmlAttributeContent,
}

pub(crate) fn resource_destination_spans(source: &str) -> Vec<SourceDestination> {
    resource_destination_spans_with_profile(source, None)
}

pub(crate) fn resource_destination_spans_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<SourceDestination> {
    if !source.contains(['[', '<']) {
        return Vec::new();
    }
    tracked_destinations(source, DestinationCollection::Resources, profile)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DestinationCollection {
    Markdown,
    Resources,
    DocumentLinks,
}

pub(super) fn document_link_spans(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<SourceDestination> {
    if !source
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(index, ch)| match ch {
            b'[' | b'<' | b'@' => true,
            b':' => inline_http_scheme_before_colon(source.as_bytes(), index),
            b'.' => inline_www_prefix_before_dot(source.as_bytes(), index),
            _ => false,
        })
    {
        return Vec::new();
    }
    tracked_destinations(source, DestinationCollection::DocumentLinks, profile)
}

fn tracked_destinations(
    source: &str,
    collection: DestinationCollection,
    profile: Option<crate::Profile>,
) -> Vec<SourceDestination> {
    let normalized = normalized::NormalizedSource::new(source);
    let source = normalized.as_str();
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    let mut tracker = DestinationTracker::new(source);
    tracker.collection = collection;
    profiler.destinations = Some(tracker);
    let _document = parse_document_inner(source, &mut profiler);
    let mut spans = profiler
        .destinations
        .map_or_else(Vec::new, |tracker| tracker.spans);
    spans.sort_by_key(|span| (span.token.range.start, span.token.range.end));
    spans.dedup_by(|right, left| right.token.range == left.token.range);
    for span in &mut spans {
        span.token.range = normalized.original_range(span.token.range.clone());
    }
    spans
}

/// Source envelopes for container fences and accepted inline code spans.
/// Transclusion uses the normal block and inline parsers to keep documentation
/// examples literal. Inline parsing is needed only when backticks are present;
/// tilde-only fences retain the metadata-only walk. No rendering or ordinary
/// destination tokens are needed. Top-level include/fence recognition remains
/// the expansion engine's contract.
pub(crate) fn transclusion_code_ranges(
    source: &str,
    skip_line: impl Fn(&str) -> bool,
    directive_line: impl Fn(&str) -> bool,
) -> Vec<Range<usize>> {
    transclusion_code_ranges_with_profile(source, skip_line, directive_line, None)
}

/// Protect literal code according to the same authoring grammar that will
/// parse the expanded source. A directive inside an accepted multiline code
/// span must never acquire include authority from a different dialect.
pub(crate) fn transclusion_code_ranges_with_profile(
    source: &str,
    skip_line: impl Fn(&str) -> bool,
    directive_line: impl Fn(&str) -> bool,
    profile: Option<crate::Profile>,
) -> Vec<Range<usize>> {
    if !source.contains(['`', '~']) {
        return Vec::new();
    }
    let normalized = normalized::NormalizedSource::new(source);
    let source = normalized.as_str();
    let mut tracker = DestinationTracker::new(source);
    tracker.container_fences = Some(Vec::new());
    tracker.inline_code = source.contains('`').then(Vec::new);
    let body = document_body(source);
    // Named snippets remove anchor-marker lines before expansion. Omit those
    // same borrowed slices here, retaining their neighbors' original addresses.
    let mut originals = split_logical_lines(body);
    originals.retain(|line| !skip_line(line));
    if tracker.inline_code.is_some() {
        tracker.directive_lines = originals
            .iter()
            .filter(|line| directive_line(line))
            .filter_map(|line| tracker.text_range(line.trim_start()))
            .collect();
    }
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    let tab_storage: Option<Vec<String>> = body.contains('\t').then(|| {
        originals
            .iter()
            .map(|line| tabs::expand(line).into_owned())
            .collect()
    });
    if let Some(storage) = &tab_storage {
        for (copied, original) in storage.iter().zip(&originals) {
            tracker.map_structural_tabs(copied, original);
            profiler.literal_tabs.structural(copied, original);
        }
    }
    let lines = if let Some(storage) = &tab_storage {
        storage.iter().map(String::as_str).collect()
    } else {
        originals
    };
    let (lines, refs, _, consumed) = collect_link_references_tracked(
        lines,
        Some(&mut tracker),
        profiler.profile,
        &mut profiler.lazy_line_padding,
    );
    profiler.destinations = Some(tracker);
    if source.contains('`') {
        // Use the same paragraph/container boundaries and speculative-work
        // limits as ordinary parsing. A backtick in a different paragraph,
        // title, HTML node, or selected source cannot open this code span.
        let _blocks =
            parse_blocks_with_reference_boundaries(&lines, &consumed, &refs, &mut profiler);
    }
    let Some(tracker) = profiler.destinations else {
        return Vec::new();
    };
    let mut ranges = tracker.container_fences.unwrap_or_default();
    ranges.extend(tracker.inline_code.unwrap_or_default());
    ranges.sort_unstable_by_key(|range| (range.start, range.end));
    // Container envelopes can overlap inline-code envelopes at their source
    // boundaries. Keep a disjoint union for expansion's one-way line cursor.
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
        .into_iter()
        .map(|range| normalized.original_range(range))
        .collect()
}

#[derive(Clone)]
struct TextRun {
    copied: Range<usize>,
    original: Range<usize>,
}

struct TextMap {
    len: usize,
    runs: Vec<TextRun>,
}

struct CharRun {
    chars: Range<usize>,
    original: Range<usize>,
}

struct CharMap {
    address: usize,
    widths: Vec<u8>,
    runs: Vec<CharRun>,
}

impl CharMap {
    /// Project accepted tokens through container copies without assigning the
    /// removed prefix between two lines to their readable text.
    fn source_ranges(&self, token: Range<usize>) -> Vec<SourceSpan> {
        let mut ranges: Vec<SourceSpan> = Vec::new();
        let first = self
            .runs
            .partition_point(|run| run.chars.end <= token.start);
        for run in &self.runs[first..] {
            if run.chars.start >= token.end {
                break;
            }
            let start = token.start.max(run.chars.start);
            let end = token.end.min(run.chars.end);
            let original = run.original.start
                + self.widths[run.chars.start..start]
                    .iter()
                    .map(|width| usize::from(*width))
                    .sum::<usize>();
            let length = self.widths[start..end]
                .iter()
                .map(|width| usize::from(*width))
                .sum::<usize>();
            if let Some(last) = ranges.last_mut()
                && last.end == original
            {
                last.end += length;
            } else {
                ranges.push(SourceSpan::new(original, original + length));
            }
        }
        ranges
    }

    fn push(&mut self, width: usize, original: Option<Range<usize>>) {
        let index = self.widths.len();
        self.widths.push(width as u8);
        let Some(original) = original else {
            return;
        };
        if let Some(last) = self.runs.last_mut() {
            // Byte checkpoints bound conversion from a char index while keeping
            // tracking much smaller than an Option<Range<usize>> per character.
            if last.chars.end == index
                && last.original.end == original.start
                && last.chars.len() < 128
            {
                last.chars.end += 1;
                last.original.end = original.end;
                return;
            }
        }
        self.runs.push(CharRun {
            chars: index..index + 1,
            original,
        });
    }

    fn source_range(&self, token: Range<usize>) -> Option<Range<usize>> {
        let mut index = self
            .runs
            .partition_point(|run| run.chars.end <= token.start);
        let first = self.runs.get(index)?;
        if first.chars.start > token.start {
            return None;
        }
        let start = first.original.start
            + self.widths[first.chars.start..token.start]
                .iter()
                .map(|width| usize::from(*width))
                .sum::<usize>();
        let mut cursor = token.start;
        let mut end = start;
        while cursor < token.end {
            let run = self.runs.get(index)?;
            if run.chars.start > cursor {
                return None;
            }
            let original = run.original.start
                + self.widths[run.chars.start..cursor]
                    .iter()
                    .map(|width| usize::from(*width))
                    .sum::<usize>();
            if original != end {
                return None;
            }
            let next = token.end.min(run.chars.end);
            end += self.widths[cursor..next]
                .iter()
                .map(|width| usize::from(*width))
                .sum::<usize>();
            cursor = next;
            index += 1;
        }
        Some(start..end)
    }
}

struct DiagnosticState {
    // Includes physical terminators, so a nested unclosed fence can stop at
    // its container's last source line without consuming following prose.
    line_ends: Vec<usize>,
    findings: Vec<ParseDiagnostic>,
}

pub(super) struct DestinationTracker {
    source_address: usize,
    source_len: usize,
    text: BTreeMap<usize, TextMap>,
    // A parser scope may register the same allocation more than once. Keep
    // the displaced map so unwinding restores its caller's source identity.
    text_order: Vec<(usize, Option<TextMap>)>,
    chars: Vec<CharMap>,
    spans: Vec<SourceDestination>,
    labels: Option<Vec<ReferenceLabelSpan>>,
    collection: DestinationCollection,
    /// Present only for the transclusion code query.
    container_fences: Option<Vec<Range<usize>>>,
    inline_code: Option<Vec<Range<usize>>>,
    directive_lines: Vec<Range<usize>>,
    diagnostics: Option<DiagnosticState>,
    navigation: Option<NavigationCapture>,
    reading: Option<InlineSourceCapture>,
    reading_line_breaks: Vec<Range<usize>>,
}

impl DestinationTracker {
    fn new(source: &str) -> Self {
        Self {
            source_address: source.as_ptr() as usize,
            source_len: source.len(),
            text: BTreeMap::new(),
            text_order: Vec::new(),
            chars: Vec::new(),
            spans: Vec::new(),
            labels: None,
            collection: DestinationCollection::Markdown,
            container_fences: None,
            inline_code: None,
            directive_lines: Vec::new(),
            diagnostics: None,
            navigation: None,
            reading: None,
            reading_line_breaks: Vec::new(),
        }
    }

    /// Track only diagnostic source envelopes in the ordinary parse. Inline
    /// character maps and editable destination/label inventories are unnecessary.
    pub(super) fn for_diagnostics(source: &str) -> Self {
        let mut tracker = Self::new(source);
        let mut end = 0;
        let line_ends = logical_lines_inclusive(source)
            .map(|line| {
                end += line.len();
                end
            })
            .collect();
        tracker.diagnostics = Some(DiagnosticState {
            line_ends,
            findings: Vec::new(),
        });
        tracker
    }

    pub(super) fn finish_diagnostics(self) -> Vec<ParseDiagnostic> {
        let mut findings = self
            .diagnostics
            .map_or_else(Vec::new, |state| state.findings);
        // Reference/fence findings come from metadata collection; resource
        // findings come from AST construction. Publish both in source order.
        findings.sort_by_key(|finding| (finding.span.start, finding.span.end, finding.code));
        findings
    }

    pub(super) fn diagnostics_only(&self) -> bool {
        self.diagnostics.is_some() && self.navigation.is_none() && self.reading.is_none()
    }

    pub(super) fn enable_navigation(&mut self) {
        self.navigation = Some(NavigationCapture::default());
    }

    pub(super) fn take_navigation(&mut self) -> NavigationCapture {
        self.navigation.take().unwrap_or_default()
    }

    pub(super) fn enable_reading(&mut self, source: &str) {
        self.reading = Some(InlineSourceCapture::new());
        let mut offset = 0;
        for line in logical_lines_inclusive(source) {
            let content_end = offset + logical_line_content(line).len();
            offset += line.len();
            if content_end < offset {
                if self.reading_line_breaks.len() == MAX_READING_LINE_BREAKS {
                    if let Some(capture) = &mut self.reading {
                        capture.refuse();
                    }
                    self.reading_line_breaks.clear();
                    return;
                }
                self.reading_line_breaks.push(content_end..offset);
            }
        }
    }

    pub(super) fn take_reading(&mut self) -> Option<Vec<InlineSourceAtom>> {
        let capture = self.reading.take()?;
        (!capture.exhausted).then(|| {
            capture
                .atoms
                .into_iter()
                .filter(|atom| atom.kind != InlineSourceKind::Text || !atom.text.is_empty())
                .collect()
        })
    }

    pub(super) fn reading_enabled(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|capture| !capture.exhausted)
    }

    fn reading_push(
        &mut self,
        kind: InlineSourceKind,
        text: String,
        ranges: Vec<SourceSpan>,
        relation: ProvenanceRelation,
        merge: bool,
    ) -> Option<usize> {
        let capture = self.reading.as_mut()?;
        let end = ranges.last().map_or_else(
            || capture.atoms.last().map_or(0, |atom| atom.end),
            |range| range.end,
        );
        capture.push(
            InlineSourceAtom {
                kind,
                text,
                ranges,
                relation,
                end,
            },
            merge,
        )
    }

    pub(super) fn reading_plain_text(&mut self, text: &str) {
        if !self.reading_enabled() || text.is_empty() {
            return;
        }
        if let Some(range) = self.text_range(text) {
            self.reading_push(
                InlineSourceKind::Text,
                text.to_string(),
                vec![SourceSpan::new(range.start, range.end)],
                ProvenanceRelation::Literal,
                true,
            );
            return;
        }
        // Copied definition-list text can include parser-inserted separators.
        // Preserve their reading text but never invent editable source bytes.
        for (index, ch) in text.char_indices() {
            let raw = &text[index..index + ch.len_utf8()];
            let ranges = self
                .text_range(raw)
                .into_iter()
                .map(|range| SourceSpan::new(range.start, range.end))
                .collect::<Vec<_>>();
            let relation = if ranges.is_empty() {
                ProvenanceRelation::DecodedText {
                    source: String::new(),
                    decoded: raw.to_string(),
                }
            } else {
                ProvenanceRelation::Literal
            };
            self.reading_push(
                InlineSourceKind::Text,
                raw.to_string(),
                ranges,
                relation,
                true,
            );
        }
    }

    pub(super) fn reading_literal(
        &mut self,
        chars: &[char],
        token: Range<usize>,
        merge: bool,
    ) -> Option<usize> {
        if !self.reading_enabled() || token.is_empty() {
            return None;
        }
        if let Some(range) = self.char_range(chars, token.clone()) {
            return self.reading.as_mut()?.literal_chars(
                &chars[token],
                SourceSpan::new(range.start, range.end),
                merge,
            );
        }
        let mut last = None;
        for index in token {
            let ranges = self.reading_ranges(chars, index..index + 1)?;
            let text = chars[index].to_string();
            let relation = if ranges.is_empty() {
                ProvenanceRelation::DecodedText {
                    source: String::new(),
                    decoded: text.clone(),
                }
            } else {
                ProvenanceRelation::Literal
            };
            last = self.reading_push(InlineSourceKind::Text, text, ranges, relation, merge);
        }
        last
    }

    pub(super) fn reading_token(
        &mut self,
        chars: &[char],
        token: Range<usize>,
        kind: InlineSourceKind,
        text: &str,
        relation: ProvenanceRelation,
    ) {
        if !self.reading_enabled() {
            return;
        }
        let Some(ranges) = self.reading_ranges(chars, token) else {
            return;
        };
        self.reading_push(kind, text.to_string(), ranges, relation, false);
    }

    pub(super) fn reading_delimited(
        &mut self,
        chars: &[char],
        token: Range<usize>,
        kind: InlineSourceKind,
        text: &str,
        delimiter: &str,
    ) {
        if !self.reading_enabled() {
            return;
        }
        self.reading_token(
            chars,
            token,
            kind,
            text,
            ProvenanceRelation::StrippedDelimiter {
                delimiter: delimiter.to_string(),
            },
        );
    }

    pub(super) fn reading_entity(&mut self, chars: &[char], token: Range<usize>, text: &str) {
        if !self.reading_enabled() {
            return;
        }
        let raw: String = chars[token.clone()].iter().collect();
        let mut decoded = text.chars();
        let first = decoded.next();
        let relation = match (first, decoded.next()) {
            (Some(decoded), None) => ProvenanceRelation::Entity {
                decoded,
                raw_entity: raw,
            },
            _ => ProvenanceRelation::DecodedText {
                source: raw,
                decoded: text.to_string(),
            },
        };
        self.reading_token(chars, token, InlineSourceKind::Text, text, relation);
    }

    pub(super) fn reading_escape(&mut self, chars: &[char], start: usize) {
        if !self.reading_enabled() {
            return;
        }
        let escaped_char = chars[start + 1];
        self.reading_token(
            chars,
            start..start + 2,
            InlineSourceKind::Text,
            &escaped_char.to_string(),
            ProvenanceRelation::Escape { escaped_char },
        );
    }

    pub(super) fn reading_trim(&mut self, count: usize) {
        if let Some(capture) = &mut self.reading {
            capture.trim_literal_suffix(count);
        }
    }

    pub(super) fn reading_end(&mut self, chars: &[char], token: Range<usize>) {
        if !self.reading_enabled() {
            return;
        }
        let start = self.char_range(chars, token.start..token.start + 1);
        let range = token
            .end
            .checked_sub(1)
            .and_then(|start| self.char_range(chars, start..token.end));
        if let (Some(start), Some(range), Some(capture)) = (start, range, &mut self.reading)
            && let Some(last) = capture
                .atoms
                .iter_mut()
                .rev()
                .find(|atom| atom.kind != InlineSourceKind::Text || !atom.text.is_empty())
            && last.end > start.start
        {
            last.end = last.end.max(range.end);
        }
    }

    pub(super) fn reading_consume_delimiter(
        &mut self,
        index: Option<usize>,
        count: usize,
        opener: bool,
    ) {
        if let (Some(index), Some(capture)) = (index, &mut self.reading) {
            capture.consume_delimiter(index, count, opener);
        }
    }

    // The displayed spelling is also the link label. It can be selected for
    // navigation, but editing it as an ordinary destination would change text.
    pub(super) fn autolink(&mut self, chars: &[char], token: Range<usize>, dest: &str) {
        if self.collection == DestinationCollection::DocumentLinks {
            self.record(chars, token.clone(), dest);
        }
        self.navigation_link(chars, token, dest);
    }

    pub(super) fn navigation_link(&mut self, chars: &[char], token: Range<usize>, dest: &str) {
        if self.navigation.is_none() {
            return;
        }
        let range = self.char_range(chars, token);
        self.navigation_reference(dest, range);
    }

    pub(super) fn navigation_reference(&mut self, dest: &str, range: Option<Range<usize>>) {
        if let Some(navigation) = &mut self.navigation {
            navigation.link(dest, range);
        }
    }

    /// This is an enclosing source span, not a claim that copied container
    /// text is contiguous. Original prefixes and line endings between its
    /// literal endpoints are deliberately included in the diagnostic range.
    pub(super) fn parse_limit(
        &mut self,
        lines: &[&str],
        code: &'static str,
        message: &'static str,
    ) {
        if self.diagnostics.is_none() {
            return;
        }
        let first = lines.iter().find_map(|line| self.text_envelope(line));
        let last = lines.iter().rev().find_map(|line| self.text_envelope(line));
        if let (Some(first), Some(last), Some(state)) = (first, last, &mut self.diagnostics)
            && first.start < last.end
        {
            state.findings.push(ParseDiagnostic::warning_with_code(
                SourceSpan::new(first.start, last.end),
                code,
                message,
            ));
        }
    }

    pub(super) fn malformed_reference(&mut self, line: &str) {
        if self.diagnostics.is_none() {
            return;
        }
        // A tab-expanded prefix is synthesized; the definition's actual
        // spelling remains one contiguous, literal suffix of the source line.
        let range = self
            .text_range(line)
            .or_else(|| self.text_range(trim_start_space_tab(line)));
        if let (Some(range), Some(state)) = (range, &mut self.diagnostics) {
            state.findings.push(ParseDiagnostic::warning_with_code(
                SourceSpan::new(range.start, range.end),
                "malformed_reference",
                "malformed link reference definition rendered as text",
            ));
        }
    }

    pub(super) fn unclosed_fence(&mut self, lines: &[&str], depth: usize) {
        if self.diagnostics.is_none() {
            return;
        }
        let first = lines.first().and_then(|line| {
            self.text_range(line)
                .or_else(|| self.text_range(trim_start_space_tab(line)))
        });
        let last = lines.iter().rev().find_map(|line| {
            let text = line.trim_end();
            let width = text.chars().next_back()?.len_utf8();
            self.text_range(&text[text.len() - width..])
        });
        if let (Some(first), Some(last), Some(state)) = (first, last, &mut self.diagnostics) {
            let (end, message) = if depth == 0 {
                (
                    self.source_len,
                    "unclosed fenced code block reaches end of document",
                )
            } else {
                let line = state.line_ends.partition_point(|&end| end < last.end);
                (
                    state.line_ends.get(line).copied().unwrap_or(last.end),
                    "unclosed fenced code block reaches end of container",
                )
            };
            state.findings.push(ParseDiagnostic::warning_with_code(
                SourceSpan::new(first.start, end),
                "unclosed_fence",
                message,
            ));
        }
    }

    /// Map the first and last literal characters while the container's copied
    /// suffixes are still registered. The envelope includes original line
    /// prefixes/newlines; callers use it to classify whole source lines, never
    /// claim that stripped Markdown markers are rendered code characters.
    pub(super) fn container_fence(&mut self, lines: &[&str]) {
        if self.container_fences.is_none() {
            return;
        }
        let first = lines.iter().find_map(|line| {
            let text = line.trim();
            let width = text.chars().next()?.len_utf8();
            self.text_range(&text[..width])
        });
        let last = lines.iter().rev().find_map(|line| {
            let text = line.trim();
            let width = text.chars().next_back()?.len_utf8();
            self.text_range(&text[text.len() - width..])
        });
        if let (Some(first), Some(last), Some(ranges)) = (first, last, &mut self.container_fences) {
            ranges.push(first.start..last.end);
        }
    }

    /// The accepted code token may cross normalized newlines and stripped
    /// container prefixes. Its first/last delimiters retain exact byte origins;
    /// their envelope classifies source lines without inventing a contiguous
    /// rendered-text mapping across those removed characters.
    pub(super) fn inline_code(&mut self, chars: &[char], token: Range<usize>) {
        if self.inline_code.is_none() || token.is_empty() {
            return;
        }
        let first = self.char_range(chars, token.start..token.start + 1);
        let last = self.char_range(chars, token.end - 1..token.end);
        if let (Some(first), Some(last), Some(ranges)) = (first, last, &mut self.inline_code)
            && first.start < last.end
        {
            ranges.push(first.start..last.end);
        }
    }

    /// Active include targets are host paths, not Markdown code openers. The
    /// expander supplies their candidate lines using its own directive grammar.
    /// A closer inside such a line still closes code started earlier. If that
    /// code owns the directive's prefix, the line is literal and later backticks
    /// on it retain ordinary Markdown meaning instead of being masked.
    pub(super) fn inline_code_opener_allowed(&self, chars: &[char], start: usize) -> bool {
        let Some(code) = &self.inline_code else {
            return true;
        };
        if self.directive_lines.is_empty() {
            return true;
        }
        let Some(opener) = self.char_range(chars, start..start + 1) else {
            return true;
        };
        let line_index = self
            .directive_lines
            .partition_point(|line| line.end <= opener.start);
        let Some(line) = self
            .directive_lines
            .get(line_index)
            .filter(|line| line.contains(&opener.start))
        else {
            return true;
        };
        // Accepted tokens append in source order. Speculative parses roll back
        // before rescanning, so ownership lookup stays logarithmic even when a
        // path contains many paired backticks.
        let code_index = code.partition_point(|span| span.end <= line.start);
        code.get(code_index)
            .is_some_and(|span| span.contains(&line.start))
    }

    pub(super) fn checkpoint(&self) -> usize {
        self.text_order.len()
    }

    pub(super) fn restore(&mut self, checkpoint: usize) {
        for (address, previous) in self.text_order.drain(checkpoint..).rev() {
            if let Some(map) = previous {
                self.text.insert(address, map);
            } else {
                self.text.remove(&address);
            }
        }
    }

    fn text_range(&self, text: &str) -> Option<Range<usize>> {
        let address = text.as_ptr() as usize;
        if let Some(offset) = address.checked_sub(self.source_address)
            && text.len() <= self.source_len.saturating_sub(offset)
            && offset <= self.source_len
        {
            return Some(offset..offset + text.len());
        }
        let (&base, map) = self.text.range(..=address).next_back()?;
        let offset = address.checked_sub(base)?;
        if offset > map.len || text.len() > map.len - offset {
            return None;
        }
        let end = offset + text.len();
        let index = map.runs.partition_point(|run| run.copied.end <= offset);
        let run = map.runs.get(index)?;
        if run.copied.start > offset || run.copied.end < end {
            return None;
        }
        let start = run.original.start + offset - run.copied.start;
        Some(start..start + text.len())
    }

    fn text_envelope(&self, text: &str) -> Option<Range<usize>> {
        if text.is_empty() {
            return None;
        }
        if let Some(range) = self.text_range(text) {
            return Some(range);
        }
        let address = text.as_ptr() as usize;
        let (&base, map) = self.text.range(..=address).next_back()?;
        let offset = address.checked_sub(base)?;
        if offset > map.len || text.len() > map.len - offset {
            return None;
        }
        let end = offset + text.len();
        let first = map
            .runs
            .get(map.runs.partition_point(|run| run.copied.end <= offset))?;
        let last = map.runs.get(
            map.runs
                .partition_point(|run| run.copied.start < end)
                .checked_sub(1)?,
        )?;
        if first.copied.start >= end || last.copied.end <= offset {
            return None;
        }
        let start = first.original.start + offset.saturating_sub(first.copied.start);
        let end = last.original.start + end.min(last.copied.end) - last.copied.start;
        (start < end).then_some(start..end)
    }

    fn push_run(runs: &mut Vec<TextRun>, copied: Range<usize>, original: Range<usize>) {
        if copied.is_empty() {
            return;
        }
        if let Some(last) = runs.last_mut()
            && last.copied.end == copied.start
            && last.original.end == original.start
        {
            last.copied.end = copied.end;
            last.original.end = original.end;
            return;
        }
        runs.push(TextRun { copied, original });
    }

    /// Register exact copied pieces. Inserted separators have no source bytes.
    pub(super) fn map_parts(&mut self, output: &str, parts: &[(usize, &str)]) {
        let mut runs = Vec::new();
        for &(offset, part) in parts {
            if let Some(original) = self.text_range(part) {
                Self::push_run(&mut runs, offset..offset + part.len(), original);
                continue;
            }
            for (index, character) in part.char_indices() {
                let end = index + character.len_utf8();
                if let Some(original) = self.text_range(&part[index..end]) {
                    Self::push_run(&mut runs, offset + index..offset + end, original);
                }
            }
        }
        if !output.is_empty() {
            let address = output.as_ptr() as usize;
            // An entirely synthesized replacement must shadow an older map
            // too; otherwise reused storage can acquire an invented origin.
            let previous = self.text.insert(
                address,
                TextMap {
                    len: output.len(),
                    runs,
                },
            );
            self.text_order.push((address, previous));
        }
    }

    /// Container helpers only alter a prefix (markers, task boxes, or tabs).
    /// Preserve the exact shared suffix; synthesized prefix characters are not
    /// assigned invented source positions.
    pub(super) fn map_suffix(&mut self, output: &str, original: &str) {
        let mut common = output
            .bytes()
            .rev()
            .zip(original.bytes().rev())
            .take_while(|(left, right)| left == right)
            .count();
        while common > 0
            && (!output.is_char_boundary(output.len() - common)
                || !original.is_char_boundary(original.len() - common))
        {
            common -= 1;
        }
        if common > 0 {
            self.map_parts(
                output,
                &[(output.len() - common, &original[original.len() - common..])],
            );
        } else {
            self.map_parts(output, &[]);
        }
    }

    /// Structural tabs can appear between several container markers. Keep
    /// every unchanged piece, including markers before the last expansion;
    /// inserted spaces have no invented source coordinates.
    pub(super) fn map_structural_tabs(&mut self, output: &str, original: &str) {
        let mut parts = Vec::new();
        let mut source_start = 0;
        let mut output_start = 0;
        for tab in tabs::expansions(original) {
            parts.push((output_start, &original[source_start..tab.source]));
            source_start = tab.source + 1;
            output_start = tab.expanded.end;
        }
        parts.push((output_start, &original[source_start..]));
        self.map_parts(output, &parts);
    }

    fn append_chars(&self, map: &mut CharMap, text: &str) {
        let mut source = text.char_indices().peekable();
        while let Some((index, character)) = source.next() {
            // The inline buffer normalizes a CRLF pair to one '\n'. Its one
            // character still covers both original bytes in editable ranges.
            let mut width = character.len_utf8();
            if character == '\r' && source.peek().is_some_and(|(_, ch)| *ch == '\n') {
                let _ = source.next();
                width += 1;
            }
            map.push(width, self.text_range(&text[index..index + width]));
        }
    }

    pub(super) fn push_chars_text(&mut self, chars: &[char], text: &str) {
        if self.diagnostics_only() {
            return;
        }
        let mut map = CharMap {
            address: chars.as_ptr() as usize,
            widths: Vec::with_capacity(chars.len()),
            runs: Vec::new(),
        };
        self.append_chars(&mut map, text);
        self.chars.push(map);
    }

    pub(super) fn push_chars_lines(
        &mut self,
        chars: &[char],
        lines: &[&str],
        padding: &LazyLinePadding,
    ) {
        if self.diagnostics_only() {
            return;
        }
        let mut map = CharMap {
            address: chars.as_ptr() as usize,
            widths: Vec::with_capacity(chars.len()),
            runs: Vec::new(),
        };
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                let terminator = self.reading.as_ref().and_then(|_| {
                    let end = self.text_envelope(lines[index - 1])?.end;
                    let index = self
                        .reading_line_breaks
                        .binary_search_by_key(&end, |range| range.start)
                        .ok()?;
                    self.reading_line_breaks.get(index).cloned()
                });
                map.push(terminator.as_ref().map_or(1, Range::len), terminator);
            }
            let text = inline_source_line(line, index == 0, index + 1 == lines.len(), padding);
            self.append_chars(&mut map, text);
        }
        self.chars.push(map);
    }

    pub(super) fn pop_chars(&mut self) {
        self.chars.pop();
    }

    pub(super) fn record(&mut self, chars: &[char], token: Range<usize>, dest: &str) {
        if self.container_fences.is_some() || self.diagnostics.is_some() {
            return;
        }
        self.record_token(chars, token, dest, DestinationSyntax::Markdown);
    }

    fn record_token(
        &mut self,
        chars: &[char],
        token: Range<usize>,
        dest: &str,
        syntax: DestinationSyntax,
    ) -> bool {
        if token.is_empty() || dest.is_empty() {
            return false;
        }
        let Some(range) = self.char_range(chars, token) else {
            return false;
        };
        self.spans.push(SourceDestination {
            token: DestinationSpan {
                range,
                dest: dest.to_string(),
            },
            syntax,
        });
        true
    }

    fn char_range(&self, chars: &[char], token: Range<usize>) -> Option<Range<usize>> {
        if token.start > token.end || token.end > chars.len() {
            return None;
        }
        let address = chars.as_ptr() as usize;
        let char_size = std::mem::size_of::<char>();
        let (map, offset) = self.chars.iter().rev().find_map(|map| {
            let bytes = address.checked_sub(map.address)?;
            if bytes % char_size != 0 {
                return None;
            }
            let offset = bytes / char_size;
            (offset <= map.widths.len() && chars.len() <= map.widths.len() - offset)
                .then_some((map, offset))
        })?;
        map.source_range(offset + token.start..offset + token.end)
    }

    fn reading_ranges(&mut self, chars: &[char], token: Range<usize>) -> Option<Vec<SourceSpan>> {
        let address = chars.as_ptr() as usize;
        let char_size = std::mem::size_of::<char>();
        let ranges = self.chars.iter().rev().find_map(|map| {
            let bytes = address.checked_sub(map.address)?;
            if bytes % char_size != 0 {
                return None;
            }
            let offset = bytes / char_size;
            if offset > map.widths.len()
                || chars.len() > map.widths.len() - offset
                || token.start > token.end
                || token.end > chars.len()
            {
                return None;
            }
            Some(map.source_ranges(offset + token.start..offset + token.end))
        });
        if ranges.is_none()
            && let Some(capture) = &mut self.reading
        {
            capture.refuse();
        }
        ranges
    }

    /// Called only after a reference use survives speculative link parsing.
    pub(super) fn reference_use(&mut self, chars: &[char], open: usize, close: usize, next: usize) {
        if self.labels.is_none() {
            return;
        }
        let (form, token) = if next == close + 1 {
            (ReferenceLabelForm::Shortcut, open + 1..close)
        } else if next == close + 3 {
            (ReferenceLabelForm::Collapsed, open + 1..close)
        } else {
            (ReferenceLabelForm::Full, close + 2..next - 1)
        };
        let Some(key) = normalize_reference_label_chars(&chars[token.clone()]) else {
            return;
        };
        let label = self.char_range(chars, token);
        let replacement = match form {
            ReferenceLabelForm::Full => label.clone(),
            ReferenceLabelForm::Collapsed => self.char_range(chars, close + 1..next),
            ReferenceLabelForm::Shortcut => self
                .char_range(chars, close..close + 1)
                .map(|range| range.end..range.end),
            ReferenceLabelForm::Definition => None,
        };
        if let Some(labels) = &mut self.labels {
            labels.push(ReferenceLabelSpan {
                key,
                form,
                label,
                replacement,
            });
        }
    }

    /// Invoked only after the Markdown parser accepts a real HTML node. Code,
    /// escaped tags, titles and failed speculative parses cannot supply URLs.
    pub(super) fn inline_html(&mut self, chars: &[char], start: usize, html: &str) {
        if self.collection == DestinationCollection::Markdown && self.navigation.is_none() {
            return;
        }
        let mut link_index = 0;
        for span in crate::safe_html::url_spans(html) {
            let begin = start + html[..span.range.start].chars().count();
            let end = begin + html[span.range.clone()].chars().count();
            if self.navigation.is_some() && span.kind == crate::safe_html::UrlKind::Link {
                let range = self.char_range(chars, begin..end).or_else(|| {
                    let content = span.quoted_content_range(html)?;
                    let begin = start + html[..content.start].chars().count();
                    self.char_range(chars, begin..begin + html[content].chars().count())
                });
                if let Some(navigation) = &mut self.navigation {
                    navigation.html(html, link_index, range);
                }
                link_index += 1;
            }
            if self.collection != DestinationCollection::Markdown
                && !self.record_token(
                    chars,
                    begin..end,
                    &span.destination,
                    DestinationSyntax::HtmlAttribute,
                )
                && let Some(content) = span.quoted_content_range(html)
            {
                let begin = start + html[..content.start].chars().count();
                let end = begin + html[content].chars().count();
                self.record_token(
                    chars,
                    begin..end,
                    &span.destination,
                    DestinationSyntax::HtmlAttributeContent,
                );
            }
        }
    }

    pub(super) fn block_html(&mut self, html: &str, lines: &[&str]) {
        if self.collection == DestinationCollection::Markdown && self.navigation.is_none() {
            return;
        }
        let mut offset = 0;
        let parts: Vec<_> = lines
            .iter()
            .map(|line| {
                let part = (offset, *line);
                offset += line.len() + 1;
                part
            })
            .collect();
        let checkpoint = self.checkpoint();
        self.map_parts(html, &parts);
        let mut link_index = 0;
        for span in crate::safe_html::url_spans(html) {
            let mapped = self
                .text_range(&html[span.range.clone()])
                .map(|range| (range, DestinationSyntax::HtmlAttribute))
                .or_else(|| {
                    let content = span.quoted_content_range(html)?;
                    Some((
                        self.text_range(&html[content])?,
                        DestinationSyntax::HtmlAttributeContent,
                    ))
                });
            if self.navigation.is_some() && span.kind == crate::safe_html::UrlKind::Link {
                if let Some(navigation) = &mut self.navigation {
                    navigation.html(
                        html,
                        link_index,
                        mapped.as_ref().map(|(range, _)| range.clone()),
                    );
                }
                link_index += 1;
            }
            if self.collection != DestinationCollection::Markdown
                && let Some((range, syntax)) = mapped
            {
                self.spans.push(SourceDestination {
                    token: DestinationSpan {
                        range,
                        dest: span.destination,
                    },
                    syntax,
                });
            }
        }
        self.restore(checkpoint);
    }

    /// Invoked only after the real paragraph-aware collector accepts a def.
    pub(super) fn reference(
        &mut self,
        lines: &[&str],
        key: &str,
        dest: &str,
    ) -> Option<Range<usize>> {
        if self.container_fences.is_some() || self.diagnostics_only() {
            return None;
        }
        let joined = lines.join("\n");
        let mut offset = 0;
        let parts: Vec<_> = lines
            .iter()
            .map(|line| {
                let part = (offset, *line);
                offset += line.len() + 1;
                part
            })
            .collect();
        let checkpoint = self.checkpoint();
        self.map_parts(&joined, &parts);
        let chars: Vec<_> = joined.chars().collect();
        self.push_chars_text(&chars, &joined);
        if self.labels.is_some() {
            let mut open = 0;
            skip_spaces(&chars, &mut open);
            let label = find_closing_bracket(&chars, open)
                .and_then(|close| self.char_range(&chars, open + 1..close));
            if let Some(labels) = &mut self.labels {
                labels.push(ReferenceLabelSpan {
                    key: key.to_string(),
                    form: ReferenceLabelForm::Definition,
                    replacement: label.clone(),
                    label,
                });
            }
        }
        let token = (|| {
            let mut index = 0;
            skip_spaces(&chars, &mut index);
            let close = find_closing_bracket(&chars, index)?;
            if chars.get(close + 1) != Some(&':') {
                return None;
            }
            index = close + 2;
            skip_spaces_or_newline(&chars, &mut index);
            let start = index;
            if parse_link_destination(&chars, &mut index)?.as_str() != dest {
                return None;
            }
            Some(start..index)
        })();
        let range = token
            .as_ref()
            .and_then(|token| self.char_range(&chars, token.clone()));
        if let Some(token) = token {
            self.record(&chars, token, dest);
        }
        self.pop_chars();
        self.restore(checkpoint);
        range
    }
}

impl ParseProfiler {
    pub(super) fn diagnostics_enabled(&self) -> bool {
        self.destinations
            .as_ref()
            .is_some_and(|tracker| tracker.diagnostics.is_some())
    }

    pub(super) fn inline_limit_diagnostic(&mut self, lines: &[&str], limit: Option<InlineLimit>) {
        if let (Some(tracker), Some(limit)) = (&mut self.destinations, limit) {
            tracker.parse_limit(lines, limit.code(), limit.message());
        }
    }

    pub(super) fn destination_checkpoint(&self) -> (usize, usize) {
        (
            self.destinations
                .as_ref()
                .map_or(0, DestinationTracker::checkpoint),
            self.lazy_line_padding.checkpoint(),
        )
    }

    pub(super) fn destination_restore(&mut self, checkpoint: (usize, usize)) {
        // Container buffers can be released immediately after this scope.
        // Restore padding even when destination tracking/profiling is disabled.
        self.lazy_line_padding.restore(checkpoint.1);
        if let Some(tracker) = &mut self.destinations {
            tracker.restore(checkpoint.0);
        }
    }

    pub(super) fn destination_suffix(&mut self, output: &str, original: &str) {
        if let Some(tracker) = &mut self.destinations {
            tracker.map_suffix(output, original);
        }
    }

    pub(super) fn destination_parts(&mut self, output: &str, parts: &[(usize, &str)]) {
        if let Some(tracker) = &mut self.destinations {
            tracker.map_parts(output, parts);
        }
    }

    pub(super) fn destination_mark(&mut self) -> (usize, usize, usize, usize) {
        self.destinations.as_mut().map_or((0, 0, 0, 0), |tracker| {
            (
                tracker.spans.len(),
                tracker.labels.as_ref().map_or(0, Vec::len),
                tracker.inline_code.as_ref().map_or(0, Vec::len),
                tracker
                    .reading
                    .as_mut()
                    .map_or(0, InlineSourceCapture::checkpoint),
            )
        })
    }

    pub(super) fn destination_rollback(&mut self, mark: (usize, usize, usize, usize)) {
        if let Some(tracker) = &mut self.destinations {
            tracker.spans.truncate(mark.0);
            if let Some(capture) = &mut tracker.reading {
                capture.rollback(mark.3);
            }
            if let Some(labels) = &mut tracker.labels {
                labels.truncate(mark.1);
            }
            if let Some(ranges) = &mut tracker.inline_code {
                ranges.truncate(mark.2);
            }
        }
    }

    /// Image alt text flattens its inline nodes, so their URLs are not emitted
    /// destinations. Accepted reference labels still determine that text and
    /// need coordinated source edits when their definitions are renamed.
    pub(super) fn destination_tokens_rollback(&mut self, mark: (usize, usize, usize, usize)) {
        if let Some(tracker) = &mut self.destinations {
            tracker.spans.truncate(mark.0);
            if let Some(capture) = &mut tracker.reading {
                capture.rollback(mark.3);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_rebasing_tracks_commonmark_links_across_colon_lines() {
        let source = "[Term\n: definition](relative.md)\n\n<img src='figure.svg'>\n";
        let spans =
            resource_destination_spans_with_profile(source, Some(crate::Profile::CommonMarkGfm));
        let tokens: Vec<_> = spans
            .iter()
            .map(|span| (&source[span.token.range.clone()], span.token.dest.as_str()))
            .collect();
        assert_eq!(
            tokens,
            [
                ("relative.md", "relative.md"),
                ("'figure.svg'", "figure.svg")
            ]
        );
    }

    #[test]
    fn commonmark_multiline_code_keeps_include_directives_literal() {
        let source = "`Term\n: definition\n{{#include secret.md}}\ntail`\n";
        let ranges = transclusion_code_ranges_with_profile(
            source,
            |_| false,
            |line| line.starts_with("{{#include"),
            Some(crate::Profile::CommonMarkGfm),
        );
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..source.len() - 1);
        for profile in [None, Some(crate::Profile::GfmPlus)] {
            assert!(
                transclusion_code_ranges_with_profile(
                    source,
                    |_| false,
                    |line| line.starts_with("{{#include"),
                    profile,
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn diagnostic_tracking_keeps_cache_reasons_without_editable_character_maps()
    -> Result<(), &'static str> {
        let hostile = format!("{}leaf{}", "[".repeat(32), "](/target)".repeat(32));
        let source = format!("{hostile}\n\n{hostile}\n\n{hostile}");
        let mut profiler = ParseProfiler::disabled();
        profiler.destinations = Some(DestinationTracker::for_diagnostics(&source));
        assert_eq!(
            parse_document_inner(&source, &mut profiler),
            parse_document(&source)
        );
        assert_eq!(
            profiler
                .inline_cache
                .get(&hostile)
                .ok_or("fallback was not cached")?
                .1,
            Some(InlineLimit::Work)
        );
        let tracker = profiler.destinations.ok_or("missing diagnostics tracker")?;
        assert!(tracker.spans.is_empty());
        assert!(tracker.labels.is_none());
        assert_eq!(
            tracker.chars.capacity(),
            0,
            "diagnostics must not retain per-character maps"
        );
        let findings = tracker.finish_diagnostics();
        assert_eq!(findings.len(), 3);
        for (diagnostic, (start, _)) in findings.iter().zip(source.match_indices(&hostile)) {
            assert_eq!(diagnostic.code, "inline_work_limit");
            assert_eq!(
                diagnostic.span,
                SourceSpan::new(start, start + hostile.len())
            );
        }
        Ok(())
    }

    #[test]
    fn normalized_inline_breaks_keep_exact_original_destination_tokens() -> Result<(), &'static str>
    {
        let source = "é\r\n[one](/a#part)\r[二](<b.png>)\n";
        let mut profiler = ParseProfiler::disabled();
        profiler.destinations = Some(DestinationTracker::new(source));
        let _parsed = parse_inlines_with_refs_profiled(source, &ReferenceMap::new(), &mut profiler);
        let tracker = profiler.destinations.ok_or("missing tracker")?;
        let tokens: Vec<_> = tracker
            .spans
            .iter()
            .map(|span| &source[span.token.range.clone()])
            .collect();
        assert_eq!(tokens, ["/a#part", "<b.png>"]);
        Ok(())
    }

    #[test]
    fn resource_spans_follow_real_html_nodes_and_preserve_markdown_only_api() {
        let source = "`<img src='code.svg'>`\n\n```html\n<a href='fenced.md'>x</a>\n```\n\n> 中 <img src='same.svg'> <a href='next.md?x=1&amp;y=2'>next</a>\n\n<div>\n<!-- <img src='comment.svg'> -->\n<img src=\"same.svg\" title=\"<a href='title.md'>\">\n<a href='block.md'>block</a>\n</div>\n\n[Markdown](real.md) ![<img src='alt.svg'>](image.svg)\n";
        let spans = tracked_destinations(source, DestinationCollection::Resources, None);
        let actual: Vec<_> = spans
            .iter()
            .map(|span| {
                (
                    &source[span.token.range.clone()],
                    span.token.dest.as_str(),
                    span.syntax != DestinationSyntax::Markdown,
                )
            })
            .collect();
        assert_eq!(
            actual,
            [
                ("'same.svg'", "same.svg", true),
                ("'next.md?x=1&amp;y=2'", "next.md?x=1&y=2", true),
                ("\"same.svg\"", "same.svg", true),
                ("'block.md'", "block.md", true),
                ("real.md", "real.md", false),
                ("image.svg", "image.svg", false),
            ]
        );
        let markdown: Vec<_> = destination_spans(source)
            .into_iter()
            .map(|span| span.dest)
            .collect();
        assert_eq!(markdown, ["real.md", "image.svg"]);
    }

    #[test]
    fn html_block_spans_keep_container_and_crlf_coordinates() {
        let source = "> <div>\r\n> <img src='one.svg'>\r\n> <a\r\n> href=\"next.md#target\">Next</a>\r\n> </div>\r\n\r\n- <img src='two.svg'>\r\n";
        let spans = tracked_destinations(source, DestinationCollection::Resources, None);
        let values: Vec<_> = spans
            .iter()
            .map(|span| &source[span.token.range.clone()])
            .collect();
        assert_eq!(values, ["'one.svg'", "\"next.md#target\"", "'two.svg'"]);
    }

    #[test]
    fn nested_registration_restores_each_displaced_utf8_origin() {
        let source = "同.png 同.png 同.png";
        let len = "同.png".len();
        let copied = source[..len].to_string();
        let mut tracker = DestinationTracker::new(source);
        let root = tracker.checkpoint();
        tracker.map_parts(&copied, &[(0, &source[..len])]);
        let outer = tracker.checkpoint();
        let second = len + 1;
        tracker.map_parts(&copied, &[(0, &source[second..second + len])]);
        let inner = tracker.checkpoint();
        let third = second * 2;
        tracker.map_parts(&copied, &[(0, &source[third..third + len])]);
        assert_eq!(tracker.text_range(&copied), Some(third..third + len));
        tracker.restore(inner);
        assert_eq!(tracker.text_range(&copied), Some(second..second + len));
        tracker.restore(outer);
        assert_eq!(tracker.text_range(&copied), Some(0..len));
        assert_eq!(tracker.text_range(&copied["同".len()..]), Some(3..len));
        tracker.restore(root);
        assert_eq!(tracker.text_range(&copied), None);
        assert!(tracker.text.is_empty());
        assert!(tracker.text_order.is_empty());
    }

    #[test]
    fn one_restore_unwinds_repeated_registration_in_reverse_order() {
        let source = "same same same";
        let copied = source[..4].to_string();
        let mut tracker = DestinationTracker::new(source);
        tracker.map_parts(&copied, &[(0, &source[..4])]);
        let checkpoint = tracker.checkpoint();
        tracker.map_parts(&copied, &[(0, &source[5..9])]);
        tracker.map_parts(&copied, &[(0, &source[10..14])]);
        tracker.restore(checkpoint);
        assert_eq!(tracker.text_range(&copied), Some(0..4));
        // Restoring the same checkpoint is idempotent.
        tracker.restore(checkpoint);
        assert_eq!(tracker.text_range(&copied), Some(0..4));
    }

    #[test]
    fn synthesized_replacements_hide_stale_origins_until_scope_exit() {
        let source = "asset.png";
        let copied = source.to_string();
        let mut tracker = DestinationTracker::new(source);
        tracker.map_parts(&copied, &[(0, source)]);
        let checkpoint = tracker.checkpoint();
        tracker.map_parts(&copied, &[]);
        assert_eq!(tracker.text_range(&copied), None);
        assert_eq!(tracker.text_range(&copied[6..]), None);
        tracker.restore(checkpoint);
        assert_eq!(tracker.text_range(&copied), Some(0..source.len()));

        tracker.map_suffix(&copied, "unmapped");
        assert_eq!(tracker.text_range(&copied), None);
        tracker.restore(checkpoint);
        assert_eq!(tracker.text_range(&copied), Some(0..source.len()));
    }

    fn tokens(source: &str) -> Vec<(&str, String)> {
        destination_spans(source)
            .into_iter()
            .map(|span| (&source[span.range], span.dest))
            .collect()
    }

    #[test]
    fn decoded_destinations_keep_exact_original_tokens_and_titles() {
        let source = "中 [a](<my file.svg?x=1&amp;y=2#part> \"Title\") ![b](a\\(b\\).png 'alt')";
        assert_eq!(
            tokens(source),
            [
                (
                    "<my file.svg?x=1&amp;y=2#part>",
                    "my file.svg?x=1&y=2#part".into()
                ),
                ("a\\(b\\).png", "a(b).png".into()),
            ]
        );
    }

    #[test]
    fn code_html_math_and_invalid_outer_links_do_not_create_tokens() {
        let source = "`[x](inline.png)` $[x](math.png)$\n\n```md\n[x](fence.png)\n```\n\n    [x](indent.png)\n\n<div>\n[x](html.png)\n</div>\n\n[a [b](inner.md)](outer.md)\n";
        assert_eq!(tokens(source), [("inner.md", "inner.md".into())]);
    }

    #[test]
    fn reference_definitions_use_the_definition_token_and_skip_literal_defs() {
        let source = "[use][id] ![image][img]\n\n[id]:\n  <guide/next.md#top>\n  \"Title\"\n\n> [img]: assets/a.png\n\n```\n[bad]: literal.png\n```\n";
        assert_eq!(
            tokens(source),
            [
                ("<guide/next.md#top>", "guide/next.md#top".into()),
                ("assets/a.png", "assets/a.png".into()),
            ]
        );
    }

    #[test]
    fn repeated_nested_container_text_keeps_distinct_source_offsets() {
        let source = "- [x] [same](pic.png)\n- [x] [same](pic.png)\n\n>\t[same](pic.png)\n\n| cell |\n| --- |\n| [same](pic.png) |\n\n[^note]: [same](pic.png)\n    ![same](other.png)\n\nTerm\n: [same](pic.png)\n";
        let spans = destination_spans(source);
        assert_eq!(spans.len(), 7);
        assert!(
            spans
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start)
        );
        assert_eq!(
            spans.iter().filter(|span| span.dest == "pic.png").count(),
            6
        );
        for span in spans {
            assert_eq!(&source[span.range], span.dest);
        }
    }

    #[test]
    fn image_descriptions_do_not_expose_hidden_image_or_link_destinations() {
        let source = "![alt [link](hidden.md) ![nested](hidden.png)](visible.png) [![yes](image.png)](link.md)";
        assert_eq!(
            tokens(source),
            [
                ("visible.png", "visible.png".into()),
                ("image.png", "image.png".into()),
                ("link.md", "link.md".into()),
            ]
        );
    }

    #[test]
    fn fragment_ranges_preserve_exact_path_query_and_encoded_separator_spelling()
    -> Result<(), &'static str> {
        let source = "中 [a](<path?x=1&amp;y=2&#35;%E7%8C%AB>) [b](path\\#old) [c](path&num;old) [d](f&#111;o.md#&#111;ld)";
        let spans = destination_spans(source);
        let mut suffixes = Vec::new();
        for span in &spans {
            let range = span.fragment_range(source).ok_or("fragment range")?;
            suffixes.push((
                &source[span.range.start..range.start],
                &source[range.clone()],
                &source[range.end..span.range.end],
            ));
        }
        assert_eq!(
            suffixes,
            [
                ("<path?x=1&amp;y=2&#35;", "%E7%8C%AB", ">"),
                ("path\\#", "old", ""),
                ("path&num;", "old", ""),
                ("f&#111;o.md#", "&#111;ld", ""),
            ]
        );
        Ok(())
    }

    #[test]
    fn fragment_ranges_use_reference_definition_tokens_and_keep_titles_outside()
    -> Result<(), &'static str> {
        let source = "[r]\r\n\r\n[r]:\r\n <guide.md?x=1&amp;y=2&num;part>\r\n \"Title\"\r\n";
        let spans = destination_spans(source);
        assert_eq!(spans.len(), 1);
        let range = spans[0].fragment_range(source).ok_or("fragment range")?;
        assert_eq!(&source[range.clone()], "part");
        assert_eq!(&source[range.end..], ">\r\n \"Title\"\r\n");
        Ok(())
    }

    #[test]
    fn fragment_ranges_reject_changed_or_invalid_tokens_and_do_not_decode_percent_hashes()
    -> Result<(), &'static str> {
        let source = "[a](<#old>) [b](path%23old) [c](#)";
        let spans = destination_spans(source);
        assert!(
            spans[0]
                .fragment_range("[a](<#new>) [b](path%23old) [c](#)")
                .is_none()
        );
        assert!(spans[1].fragment_range(source).is_none());
        assert!(
            spans[2]
                .fragment_range(source)
                .ok_or("empty fragment")?
                .is_empty()
        );
        for range in [Range { start: 2, end: 1 }, 0..usize::MAX, 1..2] {
            assert!(
                DestinationSpan {
                    range,
                    dest: "#old".into()
                }
                .fragment_range("猫")
                .is_none()
            );
        }
        Ok(())
    }
}
