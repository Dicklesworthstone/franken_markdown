//! Clean-room Markdown parser: line-based block parsing + a single-pass inline
//! parser. This is a focused CommonMark + GFM subset covering the constructs
//! that matter for documents (headings, paragraphs, fenced code, blockquotes,
//! lists + task lists, pipe tables, thematic breaks; emphasis/strong/strike,
//! code spans, links, images, autolinks, hard/soft breaks).
//!
//! It is deliberately not (yet) a full CommonMark implementation — full
//! reference conformance (remaining nested-list edge cases and HTML blocks) is
//! tracked in beads. The design priority is correct, fast handling of the
//! common 95% with zero dependencies and no `unwrap`/`panic`.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use crate::Profile;
use crate::ast::{Align, Block, Document, Inline, List, ListItem, Table};
use crate::scanner::{ParserLineScan, scan_markdown_line};
use crate::span::{ParseDiagnostic, SourceSpan, Spanned, SpannedDocument};

pub(crate) mod entities;
mod frontmatter;
mod html_blocks;
mod normalized;
mod page_breaks;
mod tabs;
mod unicode_casefold;
mod unicode_punct;

pub use frontmatter::{Frontmatter, split_frontmatter};
pub(crate) use page_breaks::{PAGE_BREAK_MARKER, is_page_break_marker};

mod destinations;
mod inline_sources;
mod navigation_sources;
mod reference_labels;
pub use destinations::DestinationSpan;
pub(crate) use destinations::inline_source_capture;
pub(crate) use destinations::{
    DestinationSyntax, resource_destination_spans, resource_destination_spans_with_profile,
};
pub(crate) use destinations::{transclusion_code_ranges, transclusion_code_ranges_with_profile};
pub(crate) use inline_sources::{InlineSourceAtom, InlineSourceKind};
pub(crate) use navigation_sources::NavigationCapture;
pub use reference_labels::{ReferenceLabelForm, ReferenceLabelSpan};

/// Exact source tokens for parsed inline link/image destinations and accepted
/// reference definitions. Ranges are UTF-8 byte offsets in this exact source,
/// sorted and deduplicated. The normal parser owns recognition, escaping and
/// container handling; code, HTML attributes and abandoned link parses are not
/// guessed from matching text. Autolinks are not included.
///
/// Definitions may be unused or shadowed, and images are included. Consumers
/// making semantic edits must prove which AST nodes a token supplies and reparse
/// the proposed result; a token alone does not authorize changing every use.
/// Tracking is opt-in and leaves the ordinary AST and parser behavior unchanged.
#[must_use]
pub fn destination_spans(source: &str) -> Vec<DestinationSpan> {
    destinations::destination_spans(source)
}

/// [`destination_spans`] using the selected authoring grammar. Source rewrites
/// must use the same profile as the document they will render, including links
/// whose labels cross a definition-list-shaped line.
#[must_use]
pub fn destination_spans_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<DestinationSpan> {
    destinations::destination_spans_with_profile(source, profile)
}

/// Return the source range and decoded URL of each clickable Markdown
/// destination, autolink, reference definition, or supported HTML href/src attribute.
/// Ranges select the URL spelling in this exact source, excluding delimiters.
/// These locations support navigation. Mutation requires separate ownership
/// checks because a reference definition may be unused or shared.
pub fn document_link_targets_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    destinations::document_link_spans(source, profile)
        .into_iter()
        .filter_map(move |span| {
            let mut range = span.token.range;
            let raw = source.get(range.clone())?;
            match span.syntax {
                DestinationSyntax::Markdown if raw.starts_with('<') && raw.ends_with('>') => {
                    range.start += 1;
                    range.end -= 1;
                }
                DestinationSyntax::HtmlAttribute
                    if raw.starts_with(['\'', '"'])
                        && raw.as_bytes().first() == raw.as_bytes().last() =>
                {
                    let inner = raw.get(1..raw.len() - 1)?;
                    let trimmed = inner.trim();
                    range.start += 1 + inner.len() - inner.trim_start().len();
                    range.end = range.start + trimmed.len();
                }
                _ => {}
            }
            (!range.is_empty()).then_some((range, span.token.dest))
        })
}

/// Source labels for accepted reference definitions and resolved reference
/// links/images, using the ordinary parser's grammar and Unicode identity.
/// Unused and shadowed definitions are included. Literal text, inline URLs,
/// code, HTML and abandoned speculative links are excluded.
///
/// Ranges address this exact UTF-8 source. An occurrence with no contiguous
/// source mapping remains in the result with absent ranges, so source editors
/// can refuse incomplete changes. See [`ReferenceLabelSpan`] for edit forms.
/// Tracking is opt-in and does not change the AST or normal parser behavior.
#[must_use]
pub fn reference_label_spans(source: &str) -> Vec<ReferenceLabelSpan> {
    destinations::reference_label_spans(source)
}

/// [`reference_label_spans`] using the selected authoring grammar.
#[must_use]
pub fn reference_label_spans_with_profile(
    source: &str,
    profile: Option<crate::Profile>,
) -> Vec<ReferenceLabelSpan> {
    destinations::reference_label_spans_with_profile(source, profile)
}

#[cfg(not(target_arch = "wasm32"))]
type ParseStageStart = std::time::Instant;
#[cfg(target_arch = "wasm32")]
type ParseStageStart = ();

#[derive(Debug, Clone)]
struct LinkReference {
    dest: String,
    title: Option<String>,
    source: Option<Range<usize>>,
}

type ReferenceMap = HashMap<String, LinkReference>;
type ConsumedReferenceLines = Vec<Range<usize>>;

const INLINE_PARSE_NOTES: &str =
    "parse inline delimiters, links, references, autolinks, code spans, and text";

const INLINE_PARSE_CACHE_MIN_BYTES: usize = 16;
const INLINE_PARSE_CACHE_MAX_KEY_BYTES: usize = 4096;
const INLINE_PARSE_CACHE_MAX_ENTRIES: usize = 512;
const INLINE_PARSE_CACHE_MAX_TOTAL_KEY_BYTES: usize = 128 * 1024;
/// Cap on distinct first-sighting hashes tracked for two-hit admission. When
/// reached, the tracker clears wholesale so late repeats in long documents
/// can still qualify after a fresh pair of sightings.
const INLINE_PARSE_CACHE_MAX_TRACKED_HASHES: usize = INLINE_PARSE_CACHE_MAX_ENTRIES;

/// Link/image labels recurse during tokenization, before the
/// separate emphasis-tree depth limit can apply. Bound that recursion and all
/// speculative inline scans within one run: rejected outer links can reparse
/// labels exponentially, while unmatched delimiters, HTML and destinations can
/// otherwise rescan overlapping suffixes quadratically.
const MAX_INLINE_PARSE_RECURSION: usize = 64;
const INLINE_PARSE_WORK_MULTIPLIER: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InlineLimit {
    Work,
    Depth,
    EmphasisWork,
    EmphasisDepth,
}

impl InlineLimit {
    fn code(self) -> &'static str {
        match self {
            Self::Work => "inline_work_limit",
            Self::Depth => "inline_depth_limit",
            Self::EmphasisWork => "emphasis_work_limit",
            Self::EmphasisDepth => "emphasis_depth_limit",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Work => {
                "inline parsing work limit reached; this inline run is rendered as literal text"
            }
            Self::Depth => {
                "inline nesting limit reached; this inline run is rendered as literal text"
            }
            Self::EmphasisWork => {
                "emphasis resolution work limit reached; remaining delimiters are rendered literally"
            }
            Self::EmphasisDepth => {
                "emphasis nesting limit reached; surplus delimiters are rendered literally"
            }
        }
    }
}

#[derive(Default)]
struct InlineWorkBudget {
    depth: usize,
    remaining: usize,
    exhausted: bool,
    limit: Option<InlineLimit>,
    // Slice addresses are valid only for the current outer inline run. Clear
    // every index before that run releases its character buffers.
    math_delimiters: HashMap<(usize, usize), MathDelimiterIndex>,
}

impl InlineWorkBudget {
    /// Charge actual inspected characters, including failed speculative parses.
    /// A scanner may finish one linear pass before charging it, so exhaustion
    /// costs at most one extra input-length scan. The outermost inline parser
    /// then preserves the complete source and discards speculative destinations.
    fn charge(&mut self, scanned: usize) -> bool {
        if self.exhausted {
            return false;
        }
        if scanned > self.remaining {
            self.exhaust(InlineLimit::Work);
            return false;
        }
        self.remaining -= scanned;
        true
    }

    fn exhaust(&mut self, limit: InlineLimit) {
        self.exhausted = true;
        // A whole-run rollback supersedes an earlier nonfatal emphasis limit.
        self.limit = Some(limit);
    }
}

#[derive(Default)]
struct InlineParseCache {
    entries: BTreeMap<String, (Vec<Inline>, Option<InlineLimit>)>,
    total_key_bytes: usize,
    // Two-hit admission: most documents contain few repeated paragraphs, so a
    // first sighting would otherwise pay the insert-side deep clone of the
    // parsed tree (key `to_string` + `inlines.to_vec()`) for a hit that never
    // comes. `entries` therefore only unlocks for a text whose FNV-1a-64 hash
    // was already seen once in this document; first sightings are recorded in
    // this bounded flat hash list (no per-text allocation, no key retention).
    // Hash collisions can only cause a spurious admission (one wasted insert),
    // never a wrong lookup, because `entries` stays keyed by the exact text.
    seen_hashes: Vec<u64>,
}

impl InlineParseCache {
    fn get(&self, text: &str) -> Option<(Vec<Inline>, Option<InlineLimit>)> {
        self.entries.get(text).cloned()
    }

    /// Two-hit admission gate: `false` on a text's first sighting (the parse
    /// result must not be stored yet), `true` from the second sighting on,
    /// which makes the caller's `insert` eligible. The second sighting still
    /// parses — by the time a repeat is known, the first tree is gone — so the
    /// earliest possible hit moves to the third sighting.
    fn admit(&mut self, text: &str) -> bool {
        let hash = inline_cache_text_hash(text);
        if self.seen_hashes.contains(&hash) {
            return true;
        }
        if self.seen_hashes.len() >= INLINE_PARSE_CACHE_MAX_TRACKED_HASHES {
            self.seen_hashes.clear();
        }
        self.seen_hashes.push(hash);
        false
    }

    fn insert(&mut self, text: &str, inlines: &[Inline], limit: Option<InlineLimit>) {
        if self.entries.contains_key(text) {
            return;
        }
        if self.entries.len() >= INLINE_PARSE_CACHE_MAX_ENTRIES
            || self.total_key_bytes.saturating_add(text.len())
                > INLINE_PARSE_CACHE_MAX_TOTAL_KEY_BYTES
        {
            return;
        }
        self.total_key_bytes += text.len();
        self.entries
            .insert(text.to_string(), (inlines.to_vec(), limit));
    }
}

#[inline(always)]
fn inline_cache_size_allows(text: &str) -> bool {
    text.len() >= INLINE_PARSE_CACHE_MIN_BYTES && text.len() <= INLINE_PARSE_CACHE_MAX_KEY_BYTES
}

/// FNV-1a 64-bit admission hash — the same construction used for content
/// fingerprints elsewhere in the crate (batch, compress, verify). Used for
/// admission only: a collision costs one pointless insert, never a false hit.
#[inline(always)]
fn inline_cache_text_hash(text: &str) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for &byte in text.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Parsed document plus parser stage attribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseProfile {
    /// Parsed renderer AST.
    pub document: Document,
    /// Stable parser stage ledger in observation order.
    pub stages: Vec<ParseStageSummary>,
}

/// Spanned parsed document plus parser stage attribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpannedParseProfile {
    /// Parsed document with source spans and diagnostics.
    pub document: SpannedDocument,
    /// Stable parser stage ledger in observation order.
    pub stages: Vec<ParseStageSummary>,
}

/// One measured parser stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseStageSummary {
    /// Stable stage identifier used by perf artifacts and Beads closeouts.
    pub stage: &'static str,
    /// Stage-specific work count: lines, blocks, inline input bytes, rows, etc.
    pub count: usize,
    /// Elapsed nanoseconds for this invocation. Zero on wasm32 until a browser
    /// clock provider exists.
    pub elapsed_ns: u128,
    /// Stage-specific input byte count when meaningful.
    pub bytes: usize,
    /// Approximate number of parser-owned objects/strings/vectors produced.
    pub allocations: usize,
    /// Short stable explanation for artifact readers.
    pub notes: &'static str,
}

/// Padding on an admitted lazy line protects paragraph ownership while nested
/// containers are split. Its byte ranges remain separate from real indentation
/// until inline tokenization. Borrowed suffixes retain that provenance.
#[derive(Default)]
struct LazyLinePadding {
    ranges: BTreeMap<usize, usize>,
    inserted: Vec<usize>,
}

impl LazyLinePadding {
    /// Delimiters must belong to the same containers as their header.
    /// Share this lookahead with reference collection so a following line
    /// cannot gain definition authority from an unmarked delimiter.
    fn table_candidate(&self, header: &str, delimiter: &str) -> bool {
        (header.contains('|') || delimiter.contains('|'))
            && !self.contains(delimiter.as_ptr() as usize)
    }

    fn contains(&self, address: usize) -> bool {
        self.ranges
            .range(..=address)
            .next_back()
            .is_some_and(|(_, end)| address < *end)
    }

    fn record(&mut self, line: &str) {
        let padding = line.len() - trim_start_space_tab(line).len();
        let start = line.as_ptr() as usize;
        if padding == 0 || self.contains(start) {
            return;
        }
        self.ranges.insert(start, start + padding);
        self.inserted.push(start);
    }

    fn checkpoint(&self) -> usize {
        self.inserted.len()
    }

    fn restore(&mut self, checkpoint: usize) {
        while self.inserted.len() > checkpoint {
            if let Some(start) = self.inserted.pop() {
                self.ranges.remove(&start);
            }
        }
    }
}

/// Provenance of tabs expanded only for structural indentation. Literal
/// consumers recover a tab only when its entire expansion survives container
/// and fence stripping; a bisected tab remains the required residual spaces.
/// Addresses identify borrowed/copy-derived source, never equal-looking text.
#[derive(Default)]
struct LiteralTabs {
    spans: BTreeMap<usize, usize>,
    inserted: Vec<(usize, Option<usize>)>,
}

impl LiteralTabs {
    fn checkpoint(&self) -> usize {
        self.inserted.len()
    }

    fn restore_checkpoint(&mut self, checkpoint: usize) {
        for (start, previous) in self.inserted.drain(checkpoint..).rev() {
            if let Some(end) = previous {
                self.spans.insert(start, end);
            } else {
                self.spans.remove(&start);
            }
        }
    }

    fn insert(&mut self, start: usize, end: usize) {
        let previous = self.spans.insert(start, end);
        self.inserted.push((start, previous));
    }

    fn structural(&mut self, output: &str, original: &str) {
        let base = output.as_ptr() as usize;
        for tab in tabs::expansions(original) {
            self.insert(base + tab.expanded.start, base + tab.expanded.end);
        }
    }

    /// Register a known leading-tab expansion, optionally after a container
    /// has consumed some of its columns. Only wholly retained tabs are owned.
    fn expanded(&mut self, output: &str, original: &str, column: usize, consumed: usize) {
        let base = output.as_ptr() as usize;
        let mut current = column;
        for byte in original.bytes() {
            let width = match byte {
                b' ' => 1,
                b'\t' => 4 - current % 4,
                _ => break,
            };
            let start = current - column;
            current += width;
            if byte == b'\t' && start >= consumed {
                let offset = start - consumed;
                if offset + width <= output.len() {
                    self.insert(base + offset, base + offset + width);
                }
            }
        }
    }

    /// Container copies retain a known suffix of one exact source allocation.
    /// Intersect with complete intervals so removed tab columns never regrow.
    fn copied_suffix(&mut self, output: &str, original: &str) {
        if self.spans.is_empty() {
            return;
        }
        let common = output
            .bytes()
            .rev()
            .zip(original.bytes().rev())
            .take_while(|(left, right)| left == right)
            .count();
        let source = original.as_ptr() as usize + original.len() - common;
        let target = output.as_ptr() as usize + output.len() - common;
        let end = source + common;
        let spans: Vec<_> = self
            .spans
            .range(source..end)
            .filter_map(|(&start, &stop)| {
                (stop <= end).then_some((target + start - source, target + stop - source))
            })
            .collect();
        for (start, stop) in spans {
            self.insert(start, stop);
        }
    }

    fn marker_body(&mut self, output: &str, original: &str, marker: &Marker<'_>) {
        let source = trim_start_space_tab(original);
        let width = if marker.ordered {
            source.bytes().take_while(u8::is_ascii_digit).count() + 1
        } else {
            1
        };
        let after_marker = &source[width..];
        if after_marker.starts_with('\t') {
            // marker_padding consumes one column of its first tab. A task
            // marker can consume more of the resulting body before its copy.
            let consumed = 1 + marker.rest.len() - output.len();
            self.expanded(output, after_marker, marker.indent + width, consumed);
        } else {
            self.copied_suffix(output, original);
        }
    }

    fn contains_complete(&self, text: &str) -> bool {
        let start = text.as_ptr() as usize;
        let end = start + text.len();
        self.spans.range(start..end).any(|(_, &stop)| stop <= end)
    }

    fn literal<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        if !self.contains_complete(text) {
            return std::borrow::Cow::Borrowed(text);
        }
        let base = text.as_ptr() as usize;
        let end = base + text.len();
        let mut output = String::with_capacity(text.len());
        let mut cursor = 0;
        for (&start, &stop) in self.spans.range(base..end) {
            if stop > end {
                continue;
            }
            let start = start - base;
            let stop = stop - base;
            output.push_str(&text[cursor..start]);
            output.push('\t');
            cursor = stop;
        }
        output.push_str(&text[cursor..]);
        std::borrow::Cow::Owned(output)
    }
}

struct ParseProfiler {
    enabled: bool,
    stages: Vec<ParseStageSummary>,
    // Select the grammar before deciding where blocks and table cells end.
    // Render-time normalization cannot recover source consumed by another cell.
    profile: Profile,
    // Reuse only outer inline handoffs. Recursive link/image/strike text is
    // parsed in place on the parent's char buffer and participates in
    // link-containment checks, so it intentionally bypasses this per-parse
    // cache (admission stays depth-0 only).
    inline_cache: InlineParseCache,
    inline_parse_depth: usize,
    inline_work: InlineWorkBudget,
    // Accepted bracket links deactivate enclosing link openers even inside an
    // image description, whose final AST keeps only flattened alternative text.
    // Scope this provenance to each speculative label; angle autolinks do not
    // deactivate bracket openers across an accepted image.
    inline_bracket_link: bool,
    protect_punctuation: bool,
    // GFM table escapes also apply inside code spans. Keep the original cell
    // source for destination tracking, and scope this decoding to its inlines.
    table_cell_code_escapes: bool,
    /// Current block-nesting recursion depth, used to bound deeply-nested
    /// blockquote/list input so pathological untrusted documents cannot overflow
    /// the stack (a DoS). Threaded for free since the profiler is already `&mut`
    /// through every block-parsing call.
    block_depth: usize,
    destinations: Option<destinations::DestinationTracker>,
    lazy_line_padding: LazyLinePadding,
    literal_tabs: LiteralTabs,
    // Only the spanned entrypoint records top-level block consumption. The
    // normal parser remains the source of truth for every block boundary.
    block_spans: Option<BlockSpanTracker>,
}

impl ParseProfiler {
    fn disabled() -> Self {
        Self {
            enabled: false,
            stages: Vec::new(),
            profile: Profile::GfmPlus,
            inline_cache: InlineParseCache::default(),
            inline_parse_depth: 0,
            inline_work: InlineWorkBudget::default(),
            inline_bracket_link: false,
            protect_punctuation: false,
            table_cell_code_escapes: false,
            block_depth: 0,
            destinations: None,
            lazy_line_padding: LazyLinePadding::default(),
            literal_tabs: LiteralTabs::default(),
            block_spans: None,
        }
    }

    fn enabled() -> Self {
        Self {
            enabled: true,
            stages: Vec::new(),
            profile: Profile::GfmPlus,
            inline_cache: InlineParseCache::default(),
            inline_parse_depth: 0,
            inline_work: InlineWorkBudget::default(),
            inline_bracket_link: false,
            protect_punctuation: false,
            table_cell_code_escapes: false,
            block_depth: 0,
            destinations: None,
            lazy_line_padding: LazyLinePadding::default(),
            literal_tabs: LiteralTabs::default(),
            block_spans: None,
        }
    }

    fn with_profile(mut self, profile: Option<crate::Profile>) -> Self {
        self.profile = profile.unwrap_or(Profile::GfmPlus);
        self
    }

    fn checkpoint(&self) -> Option<ParseStageStart> {
        if self.enabled {
            parse_stage_now()
        } else {
            None
        }
    }

    fn record_since(
        &mut self,
        stage: &'static str,
        count: usize,
        bytes: usize,
        allocations: usize,
        notes: &'static str,
        started: Option<ParseStageStart>,
    ) {
        if !self.enabled {
            return;
        }
        self.stages.push(ParseStageSummary {
            stage,
            count,
            elapsed_ns: parse_stage_elapsed_ns(started),
            bytes,
            allocations,
            notes,
        });
    }

    fn measure<T, F, C>(&mut self, stage: &'static str, notes: &'static str, f: F, counts: C) -> T
    where
        F: FnOnce() -> T,
        C: FnOnce(&T) -> (usize, usize, usize),
    {
        let started = self.checkpoint();
        let result = f();
        let (count, bytes, allocations) = if self.enabled {
            counts(&result)
        } else {
            (0, 0, 0)
        };
        self.record_since(stage, count, bytes, allocations, notes, started);
        result
    }

    fn finish(self) -> Vec<ParseStageSummary> {
        self.stages
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_stage_now() -> Option<ParseStageStart> {
    Some(std::time::Instant::now())
}

#[cfg(target_arch = "wasm32")]
fn parse_stage_now() -> Option<ParseStageStart> {
    Some(())
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_stage_elapsed_ns(started: Option<ParseStageStart>) -> u128 {
    started.map_or(0, |start| start.elapsed().as_nanos())
}

#[cfg(target_arch = "wasm32")]
fn parse_stage_elapsed_ns(_started: Option<ParseStageStart>) -> u128 {
    0
}

/// Parse a full Markdown document.
#[must_use]
pub fn parse_document(src: &str) -> Document {
    parse_document_with_profile(src, None)
}

/// Parse source using the selected authoring grammar. `None` and GFM-Plus
/// retain all extensions; CommonMark-GFM leaves definition-list-shaped text
/// in its original paragraph so inline syntax can span physical lines.
#[must_use]
pub fn parse_document_with_profile(src: &str, profile: Option<crate::Profile>) -> Document {
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    let source = normalized::NormalizedSource::new(src);
    parse_document_inner(source.as_str(), &mut profiler)
}

/// Parse and apply typographic punctuation while the tokenizer can distinguish
/// ordinary prose from a backslash escape or a character reference.
/// The returned document is ready to render. Reparse the source to reproduce
/// these choices. The AST-only smartener cannot recover the original spelling.
#[must_use]
pub fn parse_with_smart_punctuation(src: &str, profile: Option<Profile>) -> Document {
    let source = normalized::NormalizedSource::new(src);
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    profiler.protect_punctuation = src.contains(['\\', '&']);
    let mut document = parse_document_inner(source.as_str(), &mut profiler);
    crate::smart_punctuation::finish_source_punctuation(
        &mut document,
        profiler.protect_punctuation,
    );
    document
}

/// The same source-aware transform with diagnostics in original UTF-8 coordinates.
pub(crate) fn parse_smart_with_diagnostics(
    src: &str,
    profile: Option<Profile>,
) -> (Document, Vec<crate::ParseDiagnostic>) {
    let source = normalized::NormalizedSource::new(src);
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    profiler.protect_punctuation = src.contains(['\\', '&']);
    let mut parsed =
        source.restore_spanned(parse_document_spanned_inner(source.as_str(), &mut profiler));
    let diagnostics = std::mem::take(&mut parsed.diagnostics);
    let mut document = parsed.into_document();
    crate::smart_punctuation::finish_source_punctuation(
        &mut document,
        profiler.protect_punctuation,
    );
    (document, diagnostics)
}

/// Parse a full Markdown document and collect parser stage attribution.
#[must_use]
pub fn parse_document_profiled(src: &str) -> ParseProfile {
    parse_document_profiled_with_profile(src, None)
}

/// Parse with an authoring profile and collect parser stage attribution.
#[must_use]
pub fn parse_document_profiled_with_profile(
    src: &str,
    profile: Option<crate::Profile>,
) -> ParseProfile {
    let mut profiler = ParseProfiler::enabled().with_profile(profile);
    let source = normalized::NormalizedSource::new(src);
    let document = parse_document_inner(source.as_str(), &mut profiler);
    ParseProfile {
        document,
        stages: profiler.finish(),
    }
}

fn expand_leading_tabs_with_col(line: &str, start_col: usize) -> std::borrow::Cow<'_, str> {
    if !line.contains('\t') {
        return std::borrow::Cow::Borrowed(line);
    }
    let mut col = start_col;
    let mut expanded_prefix = String::new();
    let mut rest_idx = None;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => {
                col += 1;
                expanded_prefix.push(' ');
            }
            '\t' => {
                let spaces = 4 - (col % 4);
                col += spaces;
                for _ in 0..spaces {
                    expanded_prefix.push(' ');
                }
            }
            _ => {
                rest_idx = Some(idx);
                break;
            }
        }
    }
    let Some(idx) = rest_idx else {
        return std::borrow::Cow::Owned(expanded_prefix);
    };
    expanded_prefix.push_str(&line[idx..]);
    std::borrow::Cow::Owned(expanded_prefix)
}

fn parse_document_inner(src: &str, profiler: &mut ParseProfiler) -> Document {
    // Ignore a leading BOM and recognize LF, CRLF, and lone CR without rewriting
    // the source buffer. Borrowed line slices retain original byte coordinates.
    // Frontmatter (key=value between --- fences at byte 0) is document
    // metadata, not content: split it off before line scanning so it never
    // renders as a thematic break or paragraph text.
    let src = document_body(src);
    let tab_checkpoint = profiler.literal_tabs.checkpoint();
    let tab_storage: Option<Vec<String>> = if src.contains('\t') {
        Some(
            logical_lines(src)
                .map(|line| tabs::expand(line).into_owned())
                .collect(),
        )
    } else {
        None
    };
    if let Some(storage) = &tab_storage {
        for (copied, original) in storage.iter().zip(logical_lines(src)) {
            if let Some(tracker) = &mut profiler.destinations {
                tracker.map_structural_tabs(copied, original);
            }
            profiler.literal_tabs.structural(copied, original);
        }
    }
    let lines = profiler.measure(
        "line_split",
        "strip UTF-8 BOM if present and split source into logical lines",
        || {
            if let Some(storage) = &tab_storage {
                storage.iter().map(|s| s.as_str()).collect()
            } else {
                split_logical_lines(src)
            }
        },
        |lines| (lines.len(), src.len(), 1),
    );
    let reference_started = profiler.checkpoint();
    // Spanned parsing reuses this same metadata walk for malformed-reference
    // and unclosed-fence diagnostics, even when no reference candidate exists.
    let has_reference_candidate = src.contains("]:") || profiler.diagnostics_enabled();
    let (lines, refs, _, consumed_references) = if has_reference_candidate {
        collect_link_references_tracked(
            lines,
            profiler.destinations.as_mut(),
            profiler.profile,
            &mut profiler.lazy_line_padding,
        )
    } else {
        (lines, ReferenceMap::new(), false, Vec::new())
    };
    let reference_allocations = refs.len() + usize::from(!consumed_references.is_empty());
    profiler.record_since(
        "reference_collection",
        refs.len(),
        src.len(),
        reference_allocations,
        "collect link reference definitions and preserve their source block boundaries",
        reference_started,
    );
    let block_started = profiler.checkpoint();
    let blocks =
        parse_blocks_with_reference_boundaries(&lines, &consumed_references, &refs, profiler);
    let block_count = blocks.len();
    profiler.record_since(
        "block_parse_total",
        block_count,
        src.len(),
        block_count,
        "line classification, block assembly, and recursive block parsing",
        block_started,
    );
    profiler.literal_tabs.restore_checkpoint(tab_checkpoint);
    Document { blocks }
}

fn document_body(src: &str) -> &str {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    split_frontmatter(src).1
}

/// CommonMark 0.31.2 section 2.1: LF, lone CR, and CRLF each end one line.
/// Keep terminators in these borrowed slices so metadata can return an exact
/// body suffix; normal parsing strips them and inserts normalized AST breaks.
pub(crate) fn logical_lines_inclusive(mut source: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if source.is_empty() {
            return None;
        }
        let end = source.find(['\r', '\n']).map_or(source.len(), |index| {
            index
                + if source.as_bytes()[index] == b'\r'
                    && source.as_bytes().get(index + 1) == Some(&b'\n')
                {
                    2
                } else {
                    1
                }
        });
        let (line, remaining) = source.split_at(end);
        source = remaining;
        Some(line)
    })
}

fn logical_line_content(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn logical_lines(source: &str) -> impl Iterator<Item = &str> {
    logical_lines_inclusive(source).map(logical_line_content)
}

fn split_logical_lines(src: &str) -> Vec<&str> {
    let mut lines = Vec::with_capacity(logical_line_capacity_hint(src.len()));
    lines.extend(logical_lines(src));
    lines
}

fn logical_line_capacity_hint(byte_len: usize) -> usize {
    if byte_len == 0 {
        0
    } else {
        byte_len.saturating_div(24).saturating_add(1).min(65_536)
    }
}

/// Parse a document and attach top-level source spans plus recoverable parser
/// diagnostics. This is intentionally additive: the normal renderer AST remains
/// span-free.
#[must_use]
pub fn parse_document_spanned(src: &str) -> SpannedDocument {
    parse_document_spanned_with_profile(src, None)
}

/// Parse with an authoring profile and retain exact source spans and matching
/// diagnostics. All nested containers use the same selected source grammar.
#[must_use]
pub fn parse_document_spanned_with_profile(
    src: &str,
    profile: Option<crate::Profile>,
) -> SpannedDocument {
    let source = normalized::NormalizedSource::new(src);
    source.restore_spanned(parse_document_spanned_inner(
        source.as_str(),
        &mut ParseProfiler::disabled().with_profile(profile),
    ))
}

/// Apply source-aware typography while retaining the original source envelopes
/// and parser diagnostics. The transform changes only AST text/destinations;
/// its longer UTF-8 punctuation must never become source coordinates.
#[must_use]
pub fn parse_document_spanned_with_smart_punctuation(
    src: &str,
    profile: Option<crate::Profile>,
) -> SpannedDocument {
    let source = normalized::NormalizedSource::new(src);
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    profiler.protect_punctuation = src.contains(['\\', '&']);
    let mut parsed =
        source.restore_spanned(parse_document_spanned_inner(source.as_str(), &mut profiler));
    let (blocks, spans): (Vec<_>, Vec<_>) = parsed
        .blocks
        .into_iter()
        .map(|block| (block.node, block.span))
        .unzip();
    let mut document = Document { blocks };
    crate::smart_punctuation::finish_source_punctuation(
        &mut document,
        profiler.protect_punctuation,
    );
    parsed.blocks = document
        .blocks
        .into_iter()
        .zip(spans)
        .map(|(node, span)| Spanned { node, span })
        .collect();
    parsed
}

/// Book construction captures destination ownership during the SAME parse as
/// its AST and diagnostics. The transient allocation keys are consumed before
/// canonicalization, cloning, or any other AST mutation.
pub(crate) fn parse_book_document(
    src: &str,
    profile: Option<crate::Profile>,
) -> (SpannedDocument, NavigationCapture) {
    parse_book_document_with_punctuation(src, profile, false)
}

/// Retain punctuation provenance until the book consumes destination ownership.
/// The caller must remove the private text markers before exposing this tree.
pub(crate) fn parse_book_document_with_punctuation(
    src: &str,
    profile: Option<crate::Profile>,
    smart_punctuation: bool,
) -> (SpannedDocument, NavigationCapture) {
    let source = normalized::NormalizedSource::new(src);
    let mut profiler = ParseProfiler::disabled().with_profile(profile);
    profiler.protect_punctuation = smart_punctuation && src.contains(['\\', '&']);
    let (document, mut navigation) =
        parse_document_spanned_inner_with_navigation(source.as_str(), &mut profiler, true);
    navigation.restore(|range| source.original_range(range));
    (source.restore_spanned(document), navigation)
}

/// Parse a spanned document and collect parser stage attribution.
#[must_use]
pub fn parse_document_spanned_profiled(src: &str) -> SpannedParseProfile {
    parse_document_spanned_profiled_with_profile(src, None)
}

/// Parse with an authoring profile, exact spans, diagnostics and stage timing.
#[must_use]
pub fn parse_document_spanned_profiled_with_profile(
    src: &str,
    profile: Option<crate::Profile>,
) -> SpannedParseProfile {
    let mut profiler = ParseProfiler::enabled().with_profile(profile);
    let source = normalized::NormalizedSource::new(src);
    let document =
        source.restore_spanned(parse_document_spanned_inner(source.as_str(), &mut profiler));
    SpannedParseProfile {
        document,
        stages: profiler.finish(),
    }
}

fn parse_document_spanned_inner(src: &str, profiler: &mut ParseProfiler) -> SpannedDocument {
    parse_document_spanned_inner_with_navigation(src, profiler, false).0
}

fn parse_document_spanned_inner_with_navigation(
    src: &str,
    profiler: &mut ParseProfiler,
    capture_navigation: bool,
) -> (SpannedDocument, NavigationCapture) {
    let (document, navigation, _) =
        parse_document_spanned_inner_captured(src, profiler, capture_navigation, false);
    (document, navigation)
}

fn parse_document_spanned_inner_captured(
    src: &str,
    profiler: &mut ParseProfiler,
    capture_navigation: bool,
    capture_reading: bool,
) -> (
    SpannedDocument,
    NavigationCapture,
    Option<Vec<InlineSourceAtom>>,
) {
    let source_lines = source_lines(src);
    profiler.destinations = Some(destinations::DestinationTracker::for_diagnostics(src));
    if capture_navigation && let Some(tracker) = &mut profiler.destinations {
        tracker.enable_navigation();
    }
    if capture_reading && let Some(tracker) = &mut profiler.destinations {
        tracker.enable_reading(src);
    }
    profiler.block_spans = Some(BlockSpanTracker {
        lines: source_lines
            .iter()
            .map(|line| SourceSpan::new(line.start, line.end))
            .collect(),
        blocks: Vec::new(),
    });
    let document = parse_document_inner(src, profiler);
    let span_started = profiler.checkpoint();
    let spans = profiler
        .block_spans
        .take()
        .map_or_else(Vec::new, |tracker| tracker.blocks);
    profiler.record_since(
        "span_collection",
        spans.len(),
        src.len(),
        spans.len(),
        "attach parser-consumed top-level source spans for editor/WASM diagnostics",
        span_started,
    );
    let fallback = SourceSpan::new(0, src.len());
    let blocks = document
        .blocks
        .into_iter()
        .enumerate()
        .map(|(idx, block)| Spanned::new(block, spans.get(idx).copied().unwrap_or(fallback)))
        .collect();

    let mut diagnostics = profiler.destinations.take();
    let navigation = diagnostics
        .as_mut()
        .map(destinations::DestinationTracker::take_navigation)
        .unwrap_or_default();
    let reading = diagnostics
        .as_mut()
        .and_then(destinations::DestinationTracker::take_reading);
    (
        SpannedDocument {
            blocks,
            diagnostics: profiler.measure(
                "diagnostics_collection",
                "collect parser diagnostics from source-tracked metadata and bounded parsing",
                || diagnostics.map_or_else(Vec::new, |tracker| tracker.finish_diagnostics()),
                |diagnostics| (diagnostics.len(), src.len(), diagnostics.len()),
            ),
            source_len: src.len(),
        },
        navigation,
        reading,
    )
}

#[derive(Debug, Clone, Copy)]
struct SourceLine {
    start: usize,
    end: usize,
}

/// Original byte coordinates for the same logical lines the parser sees,
/// before tab expansion or reference-definition removal. Metadata never owns a
/// renderer block. All three line-ending forms retain their original byte widths.
fn source_lines(src: &str) -> Vec<SourceLine> {
    let body = document_body(src);
    let offset = src.len() - body.len();
    let address = body.as_ptr() as usize;
    logical_lines(body)
        .map(|text| {
            let start = offset + (text.as_ptr() as usize - address);
            SourceLine {
                start,
                end: start + text.len(),
            }
        })
        .collect()
}

struct BlockSpanTracker {
    /// One original span per top-level source line. Expanded tabs do not alter
    /// line count. Reference boundaries retain these coordinates, so each parsed
    /// segment records its original offset instead of joining unrelated blocks.
    lines: Vec<SourceSpan>,
    blocks: Vec<SourceSpan>,
}

impl BlockSpanTracker {
    fn record(&mut self, start: usize, end: usize) {
        self.blocks.push(span_for_lines(&self.lines, start, end));
    }
}

fn span_for_lines(lines: &[SourceSpan], start: usize, end: usize) -> SourceSpan {
    let Some(first) = lines.get(start) else {
        return SourceSpan::default();
    };
    let Some(last) = end.checked_sub(1).and_then(|idx| lines.get(idx)) else {
        return *first;
    };
    SourceSpan::new(first.start, last.end)
}

fn looks_like_reference_definition(line: &str) -> bool {
    if leading_spaces(line) > 3 {
        return false;
    }
    let t = trim_start_space_tab(line);
    t.starts_with('[') && t.contains("]:")
}

#[cfg(test)]
fn collect_link_references(lines: Vec<&str>) -> (Vec<&str>, ReferenceMap, bool, bool) {
    let (lines, refs, kept_reference_candidate, consumed) = collect_link_references_tracked(
        lines,
        None,
        Profile::GfmPlus,
        &mut LazyLinePadding::default(),
    );
    let rebuilt_lines = !consumed.is_empty();
    let kept = if rebuilt_lines {
        strip_consumed_references(Profile::GfmPlus, &lines, &consumed)
    } else {
        lines
    };
    (kept, refs, kept_reference_candidate, rebuilt_lines)
}

fn collect_link_references_tracked<'a>(
    lines: Vec<&'a str>,
    tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    padding: &mut LazyLinePadding,
) -> (Vec<&'a str>, ReferenceMap, bool, ConsumedReferenceLines) {
    let mut consumed = ConsumedReferenceLines::new();
    let mut refs = ReferenceMap::new();
    let kept_reference_candidate = collect_link_reference_metadata_at_depth(
        &lines,
        Some(&mut consumed),
        Some(&mut refs),
        tracker,
        profile,
        0,
        padding,
    );
    (lines, refs, kept_reference_candidate, consumed)
}

fn strip_consumed_references<'a>(
    profile: Profile,
    lines: &[&'a str],
    consumed: &[Range<usize>],
) -> Vec<&'a str> {
    let consumed_line_count: usize = consumed
        .iter()
        .map(|range| range.end.saturating_sub(range.start))
        .sum();
    let mut kept = Vec::with_capacity(lines.len().saturating_sub(consumed_line_count));
    let mut cursor = 0usize;

    for range in consumed {
        kept.extend_from_slice(&lines[cursor..range.start]);
        if consumed_reference_run_separates_tables(profile, lines, range) {
            kept.push("");
        }
        cursor = range.end;
    }

    kept.extend_from_slice(&lines[cursor..]);
    kept
}

fn consumed_reference_run_separates_tables(
    profile: Profile,
    lines: &[&str],
    range: &Range<usize>,
) -> bool {
    table_ends_at(profile, lines, range.start) && table_body_row_starts_at(lines, range.end)
}

fn table_ends_at(profile: Profile, lines: &[&str], end: usize) -> bool {
    if end < 2 || end > lines.len() {
        return false;
    }

    let mut first_row = end;
    while first_row > 0 {
        let previous = lines[first_row - 1];
        if !is_table_row_source(previous)
            && validated_table_delimiter_cell_count(previous).is_none()
        {
            break;
        }
        first_row -= 1;
    }

    let mut start = first_row;
    while start + 1 < end {
        if let Some(used) = table_extent(profile, &lines[start..end]) {
            if start + used == end {
                return true;
            }
            start += used;
        } else {
            start += 1;
        }
    }
    false
}

fn table_body_row_starts_at(lines: &[&str], start: usize) -> bool {
    start < lines.len() && is_table_row_source(lines[start])
}

/// Detect a GFM footnote definition start: `[^id]: content`. Returns the id
/// and the inline content after the colon. Ids follow GFM (non-empty, no
/// whitespace or brackets) plus a byte cap; HTML/PDF delimiter characters are
/// allowed so a `[^a"b]: dest` line is not stolen as a link-reference definition.
fn scan_footnote_definition(line: &str) -> Option<(String, &str)> {
    let trimmed = trim_start_space_tab(line);
    let rest = trimmed.strip_prefix("[^")?;
    let close = rest.find(']')?;
    let id = &rest[..close];
    if !is_safe_footnote_id(id) {
        return None;
    }
    let after = rest[close + 1..].strip_prefix(':')?;
    // Trailing source spaces can introduce a hard break before a continuation.
    // Remove the definition's separator indentation, not its Markdown syntax.
    Some((id.to_string(), trim_start_space_tab(after)))
}

/// Cheap check: the line starts a footnote definition (`[^id]:`).
fn footnote_definition_marker(line: &str) -> bool {
    let trimmed = trim_start_space_tab(line);
    let Some(rest) = trimmed.strip_prefix("[^") else {
        return false;
    };
    let Some(close) = rest.find(']') else {
        return false;
    };
    let id = &rest[..close];
    is_safe_footnote_id(id) && rest[close + 1..].starts_with(':')
}

/// A note owns four-column-indented continuations, including intervening blank
/// lines. A blank followed by unindented content ends the note. Share this
/// boundary between AST parsing, reference collection, and source spans.
fn footnote_extent<T>(lines: &[T], text: impl Fn(&T) -> &str) -> usize {
    let mut used = 1;
    while used < lines.len() {
        let line = text(&lines[used]);
        if is_blank_line(line) {
            let mut next = used + 1;
            while next < lines.len() && is_blank_line(text(&lines[next])) {
                next += 1;
            }
            if next == lines.len() || leading_spaces(text(&lines[next])) < 4 {
                break;
            }
            used = next;
        } else if leading_spaces(line) >= 4 {
            used += 1;
        } else {
            break;
        }
    }
    used
}

fn footnote_body_lines<'a>(lines: &[&'a str], content: &'a str) -> (Vec<&'a str>, usize) {
    let used = footnote_extent(lines, |line| *line);
    let mut body = Vec::with_capacity(used);
    body.push(content);
    body.extend(lines[1..used].iter().map(|line| strip_n(line, 4)));
    (body, used)
}

/// Preserve the established whitespace of plain, single-paragraph notes. Rich
/// bodies keep their physical lines so fences, tables, lists, and paragraph
/// boundaries reach the block parser intact.
fn footnote_body_is_plain_paragraph(profile: Profile, lines: &[&str]) -> bool {
    !inline_lines_need_physical_breaks(lines)
        && table_extent(profile, lines).is_none()
        && lines.iter().all(|line| {
            let trimmed = trim_start_space_tab(line);
            !trimmed.contains("]:")
                && !trimmed.starts_with("$$")
                && !is_definition_marker(trimmed)
                && list_marker(trimmed).is_none()
                && setext_underline(trimmed).is_none()
                && line_is_paragraph_text_with_scan(trimmed, scan_markdown_line(trimmed))
        })
}

/// Joining ordinary prose lines preserves the legacy container presentation,
/// including extra indentation in plain notes. Inline syntax must instead see
/// its real line boundaries: a newline can reject a destination, end a TeX
/// comment, belong to literal code/HTML, or become a hard/soft break. Decide
/// before trimming any source spaces or constructing a joined string.
fn inline_lines_need_physical_breaks(lines: &[&str]) -> bool {
    lines.len() > 1
        && (lines.iter().any(|line| inline_text_needs_full_parse(line))
            || lines[..lines.len() - 1]
                .iter()
                .any(|line| line.ends_with("  ")))
}

/// GFM footnote ids: non-empty, no whitespace, no brackets.
///
/// ASCII controls are also rejected (they are never useful ids). Length is
/// capped so a hostile `[^aaaa…]:` cannot allocate unbounded id copies.
/// Characters that are special in HTML attributes or PDF strings (`" < >`
/// etc.) are allowed here; emitters must attribute-escape. Rejecting them in
/// the parser made `[^a"b]: dest` a link-reference definition and deleted the
/// note.
fn is_safe_footnote_id(id: &str) -> bool {
    const MAX_FOOTNOTE_ID_BYTES: usize = 128;
    if id.is_empty() || id.len() > MAX_FOOTNOTE_ID_BYTES {
        return false;
    }
    id.chars().all(is_safe_footnote_id_char)
}

fn is_safe_footnote_id_char(c: char) -> bool {
    if c.is_whitespace() || (c as u32) < 0x20 || c == '\u{7f}' {
        return false;
    }
    !matches!(c, '[' | ']')
}

enum ReferenceContainer<'a> {
    Quote,
    Footnote { content: &'a str },
    List(Marker<'a>),
}

fn collect_link_reference_metadata_at_depth(
    lines: &[&str],
    mut consumed: Option<&mut ConsumedReferenceLines>,
    mut refs: Option<&mut ReferenceMap>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    depth: usize,
    padding: &mut LazyLinePadding,
) -> bool {
    let mut i = 0usize;
    let mut kept_reference_candidate = false;

    while let Some((start, container)) = scan_reference_metadata_until_container(
        lines,
        i,
        consumed.as_deref_mut(),
        refs.as_deref_mut(),
        tracker.as_deref_mut(),
        profile,
        depth,
        padding,
        &mut kept_reference_candidate,
    ) {
        i = start;
        let used = match container {
            ReferenceContainer::Quote => collect_blockquote_reference_metadata(
                &lines[i..],
                refs.as_deref_mut(),
                tracker.as_deref_mut(),
                profile,
                depth,
                padding,
                &mut kept_reference_candidate,
            ),
            ReferenceContainer::Footnote { content } => collect_footnote_reference_metadata(
                &lines[i..],
                content,
                refs.as_deref_mut(),
                tracker.as_deref_mut(),
                profile,
                depth,
                padding,
                &mut kept_reference_candidate,
            ),
            ReferenceContainer::List(marker) => collect_list_reference_metadata(
                &lines[i..],
                marker,
                refs.as_deref_mut(),
                tracker.as_deref_mut(),
                profile,
                depth,
                padding,
                &mut kept_reference_candidate,
            ),
        };
        i += used;
    }
    kept_reference_candidate
}

#[inline(never)]
fn collect_blockquote_reference_metadata(
    lines: &[&str],
    refs: Option<&mut ReferenceMap>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    depth: usize,
    padding: &mut LazyLinePadding,
    kept_reference_candidate: &mut bool,
) -> usize {
    let checkpoint = tracker.as_ref().map_or(0, |tracker| tracker.checkpoint());
    let padding_checkpoint = padding.checkpoint();
    let (inner, used) =
        split_blockquote_lines_tracked(profile, lines, tracker.as_deref_mut(), padding, None);
    *kept_reference_candidate |= lines[..used].iter().any(|line| line.contains("]:"));
    if depth < MAX_BLOCK_NESTING_DEPTH
        && let Some(refs) = refs
    {
        let inner_lines: Vec<&str> = inner.iter().map(|line| line.as_ref()).collect();
        collect_link_reference_metadata_at_depth(
            &inner_lines,
            None,
            Some(refs),
            tracker.as_deref_mut(),
            profile,
            depth + 1,
            padding,
        );
    }
    if let Some(tracker) = &mut tracker {
        tracker.restore(checkpoint);
    }
    padding.restore(padding_checkpoint);
    used
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn collect_footnote_reference_metadata(
    lines: &[&str],
    content: &str,
    refs: Option<&mut ReferenceMap>,
    tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    depth: usize,
    padding: &mut LazyLinePadding,
    kept_reference_candidate: &mut bool,
) -> usize {
    let (body, used) = footnote_body_lines(lines, content);
    *kept_reference_candidate |= lines[..used].iter().any(|line| line.contains("]:"));
    if depth < MAX_BLOCK_NESTING_DEPTH
        && let Some(refs) = refs
    {
        collect_link_reference_metadata_at_depth(
            &body,
            None,
            Some(refs),
            tracker,
            profile,
            depth + 1,
            padding,
        );
    }
    used
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn collect_list_reference_metadata(
    lines: &[&str],
    marker: Marker<'_>,
    refs: Option<&mut ReferenceMap>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    depth: usize,
    padding: &mut LazyLinePadding,
    kept_reference_candidate: &mut bool,
) -> usize {
    let checkpoint = tracker.as_ref().map_or(0, |tracker| tracker.checkpoint());
    let padding_checkpoint = padding.checkpoint();
    let split = split_list_items_with_first_marker_tracked(
        profile,
        lines,
        marker,
        tracker.as_deref_mut(),
        padding,
        None,
    );
    let used = split.used.max(1);
    *kept_reference_candidate |= lines[..used].iter().any(|line| line.contains("]:"));
    if depth < MAX_BLOCK_NESTING_DEPTH
        && let Some(refs) = refs
    {
        for (_, body) in &split.items {
            let body_lines: Vec<&str> = body.iter().map(|line| line.as_ref()).collect();
            collect_link_reference_metadata_at_depth(
                &body_lines,
                None,
                Some(refs),
                tracker.as_deref_mut(),
                profile,
                depth + 1,
                padding,
            );
        }
    }
    if let Some(tracker) = &mut tracker {
        tracker.restore(checkpoint);
    }
    padding.restore(padding_checkpoint);
    used
}

/// Keep leaf metadata scanning off the recursive container stack so deeply
/// nested footnotes, quotes and lists stay well within a small debug stack.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn scan_reference_metadata_until_container<'a>(
    lines: &[&'a str],
    mut i: usize,
    mut consumed: Option<&mut ConsumedReferenceLines>,
    mut refs: Option<&mut ReferenceMap>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
    profile: Profile,
    depth: usize,
    padding: &mut LazyLinePadding,
    kept_reference_candidate: &mut bool,
) -> Option<(usize, ReferenceContainer<'a>)> {
    // Whether the current position is a lazy continuation of an open top-level
    // paragraph. A link reference definition can only be *defined* at a block
    // boundary; per CommonMark it cannot interrupt a paragraph. Tracking this
    // keeps a `[label]: dest`-looking continuation line from being extracted,
    // which used to silently delete the line and merge the surrounding text
    // (e.g. `foo\n[bar]: /url\nbaz` dropped the middle line).
    let mut in_paragraph = false;
    let mut after_definition = false;

    while i < lines.len() {
        let line = lines[i];
        let follows_definition = std::mem::take(&mut after_definition);
        if is_blank_line(line) {
            in_paragraph = false;
            i += 1;
            continue;
        }

        // A container has already admitted this line as lazy paragraph content.
        // Leading reference definitions may have supplied all preceding text;
        // removing them must not turn its protective indentation into code and
        // expose following prose as a new reference-definition boundary.
        in_paragraph |= padding.contains(line.as_ptr() as usize);

        // A table header can still convert the first visible paragraph line
        // after its reference prefix. Cache its extent so this lookahead does
        // not rescan the body when the ordinary table branch consumes it.
        let possible_table = !in_paragraph
            && lines
                .get(i + 1)
                .is_some_and(|delimiter| padding.table_candidate(line, delimiter));
        let continued_table = (follows_definition && possible_table)
            .then(|| table_extent_with(profile, &lines[i..], |line| *line))
            .flatten();
        // The footnote extension can follow a definition-only prefix. Keep
        // ordinary prose, hanging code indentation and admitted lazy lines out
        // of that exception; none may acquire a note or its nested references.
        let continued_footnote = follows_definition
            && !in_paragraph
            && leading_spaces(line) <= 3
            && scan_footnote_definition(line).is_some();

        // Definitions are removed from the beginning of a paragraph, not a
        // blank-line boundary of their own. More leading definitions remain
        // eligible, but the first visible noninterrupting line still belongs
        // to that paragraph. In particular, indentation or a non-1/empty list
        // marker must not expose a following reference-looking line as a new
        // definition. Classify this first visible line exactly once: `===`
        // here has no preceding visible text to turn into a setext heading.
        let continued_definition = if follows_definition
            && !continued_footnote
            && !scanned_paragraph_interrupt(BlockStartScan::new(line, trim_space_tab(line)))
        {
            // Even a padded lazy line can complete the still-leading reference
            // prefix. Only a successfully parsed ordinary definition may bypass
            // its paragraph protection; failed candidates and footnotes cannot.
            let can_define_reference = scan_footnote_definition(line).is_none();
            let definition = can_define_reference
                .then(|| parse_multiline_reference_definition_in_paragraph(&lines[i..], true))
                .flatten();
            // A malformed leading candidate still needs the shared diagnostic
            // path below, including its definition-list ownership suppression.
            if definition.is_none()
                && continued_table.is_none()
                && !(can_define_reference && looks_like_reference_definition(line))
            {
                in_paragraph = true;
                *kept_reference_candidate |= scan_markdown_line(line).maybe_reference;
                i += 1;
                continue;
            }
            definition
        } else {
            None
        };

        // A display formula owns its entire literal body, including blank lines
        // and reference-shaped TeX. It cannot interrupt an open paragraph, and
        // its closing fence leaves the next line at a real block boundary.
        if !in_paragraph && let Some(start) = math_block_start(line) {
            i += math_block_extent(&lines[i..], start);
            continue;
        }

        // One-column tables may omit the header's pipes when the delimiter
        // supplies them. That ordinary-looking header needs the same lookahead
        // as the block parser before the plain-line fast path opens a paragraph.
        if !possible_table
            && continued_definition.is_none()
            && let Some(is_paragraph_text) = reference_collector_plain_nonblank_line_fast_path(line)
        {
            // The nonblank fast path returns false for indented code at a
            // block boundary. Indentation cannot close an already open
            // paragraph: its hanging continuation still owns any following
            // reference-shaped text, just as in the real block parser.
            in_paragraph |= is_paragraph_text;
            i += 1;
            continue;
        }

        let scan = scan_markdown_line(line);
        // Fenced code block contents are literal text, never reference
        // definitions. Skip over the whole fence (matching the block parser's
        // own fence handling) so a `[label]: dest`-looking code line is not
        // extracted and silently deleted from the rendered code block.
        if scan.maybe_fence
            && let Some((fence_ch, fence_len, _info)) = open_fence(line)
        {
            let start = i;
            i += 1;
            while i < lines.len() && !is_close_fence(lines[i], fence_ch, fence_len) {
                i += 1;
            }
            if i == lines.len()
                && let Some(tracker) = &mut tracker
            {
                tracker.unclosed_fence(&lines[start..i], depth);
            }
            i += 1; // step past the closing fence (or past end if unclosed)
            if depth > 0
                && let Some(tracker) = &mut tracker
            {
                tracker.container_fence(&lines[start..i.min(lines.len())]);
            }
            in_paragraph = false; // a code block is not paragraph text
            continue;
        }

        // A block quote is its own block. Consume the whole run — its `>` lines
        // plus any lazy paragraph continuations — exactly as the block parser
        // does, so a `[label]: dest` line that lazily
        // continues the quote's open paragraph is not mistaken for a top-level
        // boundary definition and stripped, which silently deleted the line and
        // phantom-defined the label. Recurse at this source position so earlier
        // quoted definitions keep precedence over later top-level/list ones.
        if scan.maybe_blockquote && blockquote_marker_start(line) {
            return Some((i, ReferenceContainer::Quote));
        }

        // HTML block contents are literal text, never reference definitions.
        // Skip the whole block (matching the block parser) so a `[label]: dest`-
        // looking line inside raw HTML is not extracted and resolved.
        let html_kind = scan.maybe_html.then(|| html_block_kind(line)).flatten();
        if let Some(end_cond) = html_kind
            && (!in_paragraph || end_cond.interrupts_paragraph())
        {
            i = html_block_end(lines, i, end_cond, |l| *l);
            in_paragraph = false;
            continue;
        }

        // GFM footnote definitions (`[^id]: content`) are NOT link reference
        // definitions: the footnote block parser consumes them later. Skip the
        // whole body here so it is not extracted as a `[label]: dest` link ref
        // (which would silently delete the footnote). Resolve its nested
        // definitions after removing the note indent, in source order.
        if !in_paragraph && let Some((_, content)) = scan_footnote_definition(line) {
            return Some((i, ReferenceContainer::Footnote { content }));
        }

        // A GFM table is a distinct block, so a definition after it is at a block
        // boundary — skip the table's rows. A table cannot interrupt a paragraph,
        // so this only applies at a boundary (in_paragraph false); mid-paragraph
        // the rows are absorbed as ordinary continuation via line_is_paragraph_text.
        if possible_table
            && let Some(extent) =
                continued_table.or_else(|| table_extent_with(profile, &lines[i..], |line| *line))
        {
            i += extent.lines;
            // Padding exhaustion preserves the first unadmitted row as prose.
            // It must not gain reference-definition authority merely because
            // the preceding table reached its allocation bound.
            in_paragraph = extent.padding_exhausted;
            if extent.padding_exhausted {
                // This is the paragraph's first line, not its continuation.
                // Reprocessing a rejected `===` with in_paragraph=true would
                // wrongly close a setext heading and expose the next definition.
                *kept_reference_candidate |= scan_markdown_line(lines[i]).maybe_reference;
                i += 1;
            }
            continue;
        }

        // Lists own their indented code and lazy paragraphs. Reuse their real
        // boundary before inspecting definitions, so a code example cannot
        // define a reference and a dedented definition after code is not lost.
        // Harvest item definitions now to retain first-definition source order.
        if scan.maybe_list_marker
            && let Some(marker) = list_marker(line)
            && (!in_paragraph || marker_interrupts_paragraph(&marker))
        {
            return Some((i, ReferenceContainer::List(marker)));
        }

        // Extract a reference definition only at a block boundary, never as a
        // paragraph continuation.
        if scan.maybe_reference || continued_definition.is_some() {
            if (!in_paragraph || continued_definition.is_some())
                && let Some((label, mut reference, used)) = continued_definition
                    .or_else(|| parse_multiline_reference_definition(&lines[i..]))
            {
                if let Some(tracker) = &mut tracker {
                    reference.source =
                        tracker.reference(&lines[i..i + used], &label, &reference.dest);
                }
                if let Some(refs) = &mut refs {
                    refs.entry(label).or_insert(reference);
                }
                if let Some(consumed) = consumed.as_mut() {
                    push_consumed_reference_range(consumed, i..i + used);
                }
                i += used;
                // Keep collecting a leading definition prefix without losing
                // the paragraph's continuation rules for its first visible line.
                in_paragraph = false;
                after_definition = true;
                continue;
            }

            if !in_paragraph
                && looks_like_reference_definition(line)
                && let Some(tracker) = &mut tracker
                // After reference parsing rejects it, the same source may be
                // a valid definition-list term. Share that parser's boundary
                // scan rather than diagnosing syntax another block owns.
                && (profile == Profile::CommonMarkGfm
                    || definition_list_term_line_count(&lines[i..]).is_none())
            {
                tracker.malformed_reference(line);
            }
            *kept_reference_candidate = true;
        }

        // A setext underline (`===`/`---`) following paragraph text closes that
        // paragraph into a heading — the block parser does exactly this — so the
        // next line is at a block boundary. Without this, a `===` (which
        // `line_is_paragraph_text` treats as ordinary text) would keep the
        // paragraph "open" and a following reference definition would be wrongly
        // absorbed as a lazy continuation and dropped.
        if in_paragraph && scan.maybe_setext_underline && setext_underline(line).is_some() {
            in_paragraph = false;
            i += 1;
            continue;
        }

        // Any other non-blank line is paragraph text — so a following
        // `[label]: dest` line is a lazy continuation, not a definition — unless
        // it begins a different block, which closes/prevents a paragraph.
        in_paragraph = line_is_paragraph_text_with_scan(line, scan)
            || (in_paragraph && html_kind.is_some_and(|end| !end.interrupts_paragraph()));
        i += 1;
    }
    None
}

fn push_consumed_reference_range(consumed: &mut ConsumedReferenceLines, range: Range<usize>) {
    if range.start >= range.end {
        return;
    }
    if let Some(previous) = consumed.last_mut()
        && range.start <= previous.end
    {
        previous.end = previous.end.max(range.end);
        return;
    }
    consumed.push(range);
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn reference_collector_plain_line_fast_path(line: &str) -> Option<bool> {
    if is_blank_line(line) {
        return Some(false);
    }
    reference_collector_plain_nonblank_line_fast_path(line)
}

fn reference_collector_plain_nonblank_line_fast_path(line: &str) -> Option<bool> {
    let indent = leading_spaces(line);
    if indent >= 4 {
        return Some(false);
    }
    if reference_collector_needs_block_scan_after_indent(line, indent) {
        return None;
    }
    Some(true)
}

fn reference_collector_needs_block_scan_after_indent(line: &str, indent: usize) -> bool {
    let bytes = line.as_bytes();
    let tail = bytes.get(indent..).unwrap_or_default();
    let Some(&first) = tail.first() else {
        return false;
    };

    match first {
        b'[' | b'#' | b'>' | b'<' | b'`' | b'~' | b'=' | b'-' | b'*' | b'_' | b'+' => true,
        b'0'..=b'9' => reference_collector_ordered_marker_candidate(tail) || tail.contains(&b'|'),
        _ => tail.contains(&b'|'),
    }
}

fn reference_collector_ordered_marker_candidate(bytes: &[u8]) -> bool {
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 || digits > 9 {
        return false;
    }
    let Some((&marker, rest)) = bytes.get(digits..).and_then(|tail| tail.split_first()) else {
        return false;
    };
    matches!(marker, b'.' | b')') && rest.first().is_none_or(|byte| matches!(byte, b' ' | b'\t'))
}

/// If `lines` begins with a GFM pipe table (a row followed by a delimiter row of
/// matching column count), return how many lines it spans; otherwise `None`.
/// Mirrors `parse_table_profiled`'s extent + column-count validation exactly
/// (same `split_table_row`, same body-row loop) but without rendering cells, so
/// reference-definition collection can skip a table's rows — a table is a
/// distinct block, so a following definition is at a block boundary, not a
/// paragraph continuation.
fn table_extent(profile: Profile, lines: &[&str]) -> Option<usize> {
    table_extent_with(profile, lines, |line| *line).map(|extent| extent.lines)
}

struct TableExtent {
    lines: usize,
    padding_exhausted: bool,
}

fn table_extent_with<T>(
    profile: Profile,
    lines: &[T],
    text: impl Fn(&T) -> &str,
) -> Option<TableExtent> {
    if lines.len() < 2 {
        return None;
    }
    let header = text(&lines[0]);
    let delimiter = text(&lines[1]);
    if !is_table_header_source(header, delimiter) {
        return None;
    }
    let delimiter_cols = validated_table_delimiter_cell_count(delimiter)?;
    let cols = split_table_row_cell_count(profile, header);
    if cols == 0 || delimiter_cols != cols {
        return None;
    }
    let mut body = TableBodyState::new(cols);
    let mut i = 2;
    while i < lines.len() {
        let line = text(&lines[i]);
        if !is_table_row_source(line) {
            break;
        }
        if !body.admit_columns(split_table_row_cell_count(profile, line)) {
            return Some(TableExtent {
                lines: i,
                padding_exhausted: true,
            });
        }
        i += 1;
    }
    Some(TableExtent {
        lines: i,
        padding_exhausted: false,
    })
}

// Only generated padding counts toward this limit; ordinary complete tables
// remain proportional to their source. At most 512K empty cell vectors (12 MiB
// on 64-bit targets) may be synthesized per table. The first row beyond this
// budget and its ordinary continuations stay intact as a paragraph.
const MAX_TABLE_PADDING_CELLS: usize = 512 * 1024;

#[derive(Clone, Copy)]
struct TableBodyState {
    columns: usize,
    padding_left: usize,
}

impl TableBodyState {
    const fn new(columns: usize) -> Self {
        Self {
            columns,
            padding_left: MAX_TABLE_PADDING_CELLS,
        }
    }

    fn admit_columns(&mut self, source_columns: usize) -> bool {
        let needed = self.columns.saturating_sub(source_columns);
        if needed > self.padding_left {
            return false;
        }
        self.padding_left -= needed;
        true
    }
}

/// A table needs an explicit pipe in its header or delimiter. Without either,
/// a one-column `Title\n---` remains a setext heading rather than a table.
fn is_table_header_source(header: &str, delimiter: &str) -> bool {
    (header.contains('|') || delimiter.contains('|')) && is_table_row_source(header)
}

/// Ordinary text becomes a table body row even without a pipe: GFM pads a short
/// row with empty cells. A table leaf must stay a table while containers decide
/// whether a dedented line is lazy. Block markers keep their priority: a list's
/// first line must not become a top-level table header, and a following fence
/// must not become a row whose
/// literal definitions gain scope. Share admission with reference collection
/// and container laziness. Preserve the established boundary for unpiped link
/// definition prefixes, including multiline labels/titles. Pipe-bearing
/// reference-looking source remains cell content, as before.
fn is_table_row_source(line: &str) -> bool {
    if is_blank_line(line) {
        return false;
    }
    if !line.contains('|')
        && trim_start_space_tab(line).starts_with('[')
        && ReferenceDefinitionScan::new().line(line).is_some()
    {
        return false;
    }
    let scan = BlockStartScan::new(line, trim_space_tab(line));
    !scanned_thematic_break(scan)
        && scanned_atx_heading(scan).is_none()
        && scanned_open_fence(scan).is_none()
        && !scanned_indented_code_start(scan)
        && !scanned_blockquote_start(scan)
        && scanned_html_block_kind(scan).is_none()
        && scanned_list_marker(scan).is_none()
        && !footnote_definition_marker(line)
        && math_block_start(line).is_none()
}

/// True when `line` is ordinary paragraph text: a non-blank line that does not
/// begin a different block. This mirrors the block parser's own
/// paragraph-continuation rule (the break conditions in
/// `parse_blocks_with_refs_profiled`), so reference-definition collection agrees
/// with where an open paragraph actually exists and never mistakes a real block
/// opener for paragraph text (which would wrongly suppress a valid definition).
#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn line_is_paragraph_text(line: &str) -> bool {
    line_is_paragraph_text_with_scan(line, scan_markdown_line(line))
}

fn line_is_paragraph_text_with_scan(line: &str, scan: ParserLineScan) -> bool {
    if is_blank_line(line) {
        return false;
    }

    if line_is_plain_paragraph_fast_path(line, scan) {
        return true;
    }

    (!scan.maybe_thematic_break || !is_thematic_break(line))
        && (!scan.maybe_heading_marker || atx_heading(line).is_none())
        && (!scan.maybe_fence || open_fence(line).is_none())
        && !indented_code_start(line)
        && (!scan.maybe_blockquote || !blockquote_marker_start(line))
        && (!scan.maybe_html || !html_block_start(line))
        && (!scan.maybe_list_marker || !list_marker_interrupts_paragraph(line))
}

fn line_is_plain_paragraph_fast_path(line: &str, scan: ParserLineScan) -> bool {
    if line
        .as_bytes()
        .first()
        .is_some_and(|byte| is_space_or_tab_byte(*byte))
    {
        return false;
    }

    !scan.maybe_thematic_break
        && !scan.maybe_heading_marker
        && !scan.maybe_fence
        && !scan.maybe_blockquote
        && !scan.maybe_html
        && !scan.maybe_list_marker
}
/// Defensive recursion bound for block nesting (blockquotes, lists). Real
/// documents nest only a handful of levels; this cap is far beyond any legitimate
/// use yet low enough that even a debug build (with large stack frames) cannot
/// overflow on adversarial input such as `">".repeat(100_000)`.
const MAX_BLOCK_NESTING_DEPTH: usize = 128;

/// Recurse into nested block content (a blockquote body or a list item body) with
/// a depth guard. Past [`MAX_BLOCK_NESTING_DEPTH`] levels, stop nesting and emit
/// the remaining content as one flat paragraph instead of recursing — this keeps
/// the text while making a stack-overflow DoS on deeply-nested untrusted input
/// impossible. Inline parsing is iterative (bounded), so the fallback is safe.
fn parse_blocks_bounded(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Block> {
    // The document pass already bound references from every admitted container.
    // Here only definitions directly owned by this block slice can split it.
    // Descending again would stack a second full-depth reference walk on top
    // of the active block parser at every nesting level.
    let mut consumed = ConsumedReferenceLines::new();
    if lines.iter().any(|line| line.contains("]:")) {
        collect_link_reference_metadata_at_depth(
            lines,
            Some(&mut consumed),
            None,
            None,
            profiler.profile,
            profiler.block_depth + 1,
            &mut profiler.lazy_line_padding,
        );
    }
    if profiler.block_depth >= MAX_BLOCK_NESTING_DEPTH {
        return parse_blocks_depth_fallback(lines, &consumed, refs, profiler);
    }
    profiler.block_depth += 1;
    let blocks = parse_blocks_with_reference_boundaries(lines, &consumed, refs, profiler);
    profiler.block_depth -= 1;
    blocks
}

#[inline(never)]
fn parse_blocks_depth_fallback(
    lines: &[&str],
    consumed: &[Range<usize>],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Block> {
    let kept = strip_consumed_references(profiler.profile, lines, consumed);
    let text = kept.join("\n");
    let trimmed = trim_unicode_ws(&text);
    if trimmed.is_empty() {
        return Vec::new();
    }
    let checkpoint = profiler.destination_checkpoint();
    if profiler.diagnostics_enabled() {
        let mut offset = 0;
        let parts: Vec<_> = kept
            .iter()
            .map(|line| {
                let part = (offset, *line);
                offset += line.len() + 1;
                part
            })
            .collect();
        profiler.destination_parts(&text, &parts);
        if let Some(tracker) = &mut profiler.destinations {
            tracker.parse_limit(
                &[trimmed],
                "block_depth_limit",
                "block nesting limit reached; remaining block structure is rendered as one paragraph",
            );
        }
    }
    let inlines = parse_inlines_with_refs_profiled(trimmed, refs, profiler);
    profiler.destination_restore(checkpoint);
    vec![Block::Paragraph(inlines)]
}

#[derive(Clone, Copy)]
struct BlockStartScan<'a> {
    line: &'a str,
    trimmed: &'a str,
    indent: usize,
}

impl<'a> BlockStartScan<'a> {
    fn new(line: &'a str, trimmed: &'a str) -> Self {
        Self {
            line,
            trimmed,
            indent: leading_spaces(line),
        }
    }

    fn after_indent(self) -> Option<&'a str> {
        (self.indent <= 3).then(|| &self.line[self.indent..])
    }

    fn after_indent_first(self) -> Option<u8> {
        self.after_indent()
            .and_then(|tail| tail.as_bytes().first().copied())
    }

    fn first_trimmed(self) -> Option<u8> {
        self.trimmed.as_bytes().first().copied()
    }
}

fn scanned_thematic_break(scan: BlockStartScan<'_>) -> bool {
    scan.indent <= 3
        && matches!(scan.first_trimmed(), Some(b'-' | b'*' | b'_'))
        && thematic_break_trimmed(scan.trimmed)
}

fn scanned_atx_heading(scan: BlockStartScan<'_>) -> Option<(u8, &str)> {
    let tail = scan.after_indent()?;
    (tail.as_bytes().first() == Some(&b'#'))
        .then(|| atx_heading_after_indent(tail))
        .flatten()
}

fn scanned_open_fence(scan: BlockStartScan<'_>) -> Option<(char, usize, &str)> {
    let tail = scan.after_indent()?;
    matches!(tail.as_bytes().first(), Some(b'`' | b'~'))
        .then(|| open_fence_after_indent(tail))
        .flatten()
}

fn scanned_indented_code_start(scan: BlockStartScan<'_>) -> bool {
    scan.indent >= 4
}

fn scanned_blockquote_start(scan: BlockStartScan<'_>) -> bool {
    scan.after_indent_first() == Some(b'>')
}

fn scanned_html_block_kind(scan: BlockStartScan<'_>) -> Option<HtmlBlockEnd> {
    scan.after_indent()
        .filter(|tail| tail.as_bytes().first() == Some(&b'<'))
        .and_then(html_block_kind_from_block_start)
}

fn scanned_html_paragraph_interrupt(scan: BlockStartScan<'_>) -> bool {
    scanned_html_block_kind(scan).is_some_and(HtmlBlockEnd::interrupts_paragraph)
}

fn scanned_list_marker(scan: BlockStartScan<'_>) -> Option<Marker<'_>> {
    matches!(
        scan.after_indent_first(),
        Some(b'-' | b'*' | b'+' | b'0'..=b'9')
    )
    .then(|| list_marker(scan.line))
    .flatten()
}

fn scanned_list_marker_interrupts_paragraph(scan: BlockStartScan<'_>) -> bool {
    scanned_list_marker(scan)
        .as_ref()
        .is_some_and(marker_interrupts_paragraph)
}

fn scanned_setext_underline(scan: BlockStartScan<'_>) -> Option<u8> {
    (scan.indent <= 3 && matches!(scan.first_trimmed(), Some(b'=' | b'-')))
        .then(|| setext_underline_trimmed(scan.trimmed))
        .flatten()
}

fn scanned_paragraph_interrupt(scan: BlockStartScan<'_>) -> bool {
    // CommonMark: an indented code block cannot interrupt a paragraph (it is
    // hanging indent / lazy continuation). The block-start path still opens
    // indented code at a real boundary.
    scanned_thematic_break(scan)
        || scanned_atx_heading(scan).is_some()
        || scanned_open_fence(scan).is_some()
        || scanned_blockquote_start(scan)
        || scanned_html_paragraph_interrupt(scan)
        || scanned_list_marker_interrupts_paragraph(scan)
}

/// Definitions are invisible content, but still terminate preceding blocks.
/// Parsing the original slices on either side prevents distinct lists, code
/// blocks or tables from being joined when their separating definition vanishes.
/// Their following noninterrupting content remains in the reference paragraph.
fn parse_blocks_with_reference_boundaries(
    lines: &[&str],
    consumed: &[Range<usize>],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Block> {
    if consumed.is_empty() {
        return parse_blocks_with_refs_profiled(lines, refs, profiler, 0, false);
    }
    let mut blocks = Vec::new();
    let mut start = 0;
    for range in consumed {
        blocks.extend(parse_blocks_with_refs_profiled(
            &lines[start..range.start],
            refs,
            profiler,
            start,
            start > 0,
        ));
        start = range.end;
    }
    blocks.extend(parse_blocks_with_refs_profiled(
        &lines[start..],
        refs,
        profiler,
        start,
        true,
    ));
    blocks
}

/// A marker whose body consumes another level of the shared nesting budget.
enum BlockContainer<'a> {
    Footnote { id: String, content: &'a str },
    Quote,
    List(Marker<'a>),
}

fn parse_blocks_with_refs_profiled(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    source_line_offset: usize,
    after_reference: bool,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while let Some((start, container)) = parse_until_container(
        lines,
        refs,
        profiler,
        source_line_offset,
        after_reference,
        &mut blocks,
        i,
    ) {
        i = start;
        match container {
            BlockContainer::Footnote { id, content } => {
                let (block, used) =
                    parse_footnote_container(&lines[i..], id, content, refs, profiler);
                blocks.push(block);
                i += used;
            }
            BlockContainer::Quote => {
                let (block, used) = parse_blockquote_container(&lines[i..], refs, profiler);
                blocks.push(block);
                i += used;
            }
            BlockContainer::List(marker) => {
                let started = profiler.checkpoint();
                let (list, used) =
                    parse_list_profiled_with_first_marker(&lines[i..], refs, profiler, marker);
                profiler.record_since(
                    "list_block",
                    used,
                    if profiler.enabled {
                        lines[i..i + used].iter().map(|line| line.len()).sum()
                    } else {
                        0
                    },
                    1 + list.items.len(),
                    "parse one ordered/unordered/task list block",
                    started,
                );
                blocks.push(Block::List(list));
                i += used;
            }
        }
        if profiler.block_depth == 0
            && let Some(spans) = &mut profiler.block_spans
        {
            spans.record(start + source_line_offset, i + source_line_offset);
        }
    }
    blocks
}

#[inline(never)]
fn parse_plain_footnote_paragraph(
    body: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Block> {
    let mut text = String::new();
    let mut parts = profiler.destinations.is_some().then(Vec::new);
    for (index, line) in body.iter().enumerate() {
        // The plain-note shortcut historically trimmed the first
        // line after its marker. Keep those bytes stable when no
        // explicit hard break requires the physical-line parser.
        let line = if index == 0 {
            trim_end_space_tab(line)
        } else {
            *line
        };
        if index > 0 {
            text.push(' ');
        }
        if let Some(parts) = &mut parts {
            parts.push((text.len(), line));
        }
        text.push_str(line);
    }
    if let Some(parts) = parts {
        profiler.destination_parts(&text, &parts);
    }
    vec![Block::Paragraph(parse_inlines_with_refs_profiled(
        &text, refs, profiler,
    ))]
}

#[inline(never)]
fn parse_footnote_container(
    lines: &[&str],
    id: String,
    content: &str,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> (Block, usize) {
    let started = profiler.checkpoint();
    let checkpoint = profiler.destination_checkpoint();
    let (body, used) = footnote_body_lines(lines, content);
    let byte_len = body.iter().map(|line| line.len()).sum();
    let inner_blocks = if footnote_body_is_plain_paragraph(profiler.profile, &body) {
        parse_plain_footnote_paragraph(&body, refs, profiler)
    } else {
        parse_blocks_bounded(&body, refs, profiler)
    };
    profiler.record_since(
        "footnote_definition",
        used,
        byte_len,
        inner_blocks.len(),
        "parse one GFM footnote definition and its block content",
        started,
    );
    profiler.destination_restore(checkpoint);
    (
        Block::FootnoteDefinition {
            id,
            blocks: inner_blocks,
        },
        used,
    )
}

#[inline(never)]
fn parse_blockquote_container(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> (Block, usize) {
    let started = profiler.checkpoint();
    let checkpoint = profiler.destination_checkpoint();
    let tab_checkpoint = profiler.literal_tabs.checkpoint();
    let (inner, used) = split_blockquote_lines_tracked(
        profiler.profile,
        lines,
        profiler.destinations.as_mut(),
        &mut profiler.lazy_line_padding,
        Some(&mut profiler.literal_tabs),
    );
    let inner_line_count = inner.len();
    let inner_bytes = if profiler.enabled {
        inner.iter().map(|line| line.len()).sum()
    } else {
        0
    };
    let inner_str_refs: Vec<&str> = inner.iter().map(|s| s.as_ref()).collect();
    let inner_blocks = parse_blocks_bounded(&inner_str_refs, refs, profiler);
    profiler.record_since(
        "blockquote_block",
        inner_line_count,
        inner_bytes,
        inner_line_count + inner_blocks.len(),
        "parse one blockquote and recursively parse its inner blocks",
        started,
    );
    profiler.literal_tabs.restore_checkpoint(tab_checkpoint);
    profiler.destination_restore(checkpoint);
    (Block::BlockQuote(inner_blocks), used)
}

/// Consume a whole run of leaf blocks and return before descending into
/// any container. The scanner's temporaries (fences, tables, HTML, inline
/// text and profile data) must not stay on the stack at every level of a
/// nested list, blockquote or footnote. Keep one scan and the same block
/// precedence even for mixed containers and leaves.
#[inline(never)]
fn parse_until_container<'a>(
    lines: &[&'a str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    source_line_offset: usize,
    after_reference: bool,
    blocks: &mut Vec<Block>,
    mut i: usize,
) -> Option<(usize, BlockContainer<'a>)> {
    let mut table_padding_fallback = false;
    // Record leaf spans at the next iteration or EOF. The caller owns
    // container spans because it alone knows where the body ends.
    let track_spans = profiler.block_depth == 0 && profiler.block_spans.is_some();
    let mut block_start = None;
    'blocks: while i < lines.len() {
        if let Some(start) = block_start.take()
            && let Some(spans) = &mut profiler.block_spans
        {
            spans.record(start + source_line_offset, i + source_line_offset);
        }
        let line = lines[i];
        // Reference removal can leave an admitted lazy continuation first in
        // this slice. Its protective padding still belongs to prose; it cannot
        // become an indented code block or a new footnote/definition-list body.
        let force_paragraph = std::mem::take(&mut table_padding_fallback)
            || profiler.lazy_line_padding.contains(line.as_ptr() as usize);
        let trimmed = trim_space_tab(line);
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if track_spans {
            block_start = Some(i);
        }
        let scan = BlockStartScan::new(line, trimmed);
        // Tables and enabled definition lists can convert the first visible
        // text of this paragraph after its reference prefix is removed. Lazy
        // padding and table-budget fallbacks still forbid that conversion.
        let allow_paragraph_extensions = !force_paragraph;
        let force_paragraph =
            force_paragraph || (after_reference && i == 0 && !scanned_paragraph_interrupt(scan));
        if scanned_thematic_break(scan) {
            blocks.push(Block::ThematicBreak);
            i += 1;
            continue;
        }
        if let Some((level, text)) = scanned_atx_heading(scan) {
            let started = profiler.checkpoint();
            let inlines = parse_inlines_with_refs_profiled(text, refs, profiler);
            profiler.record_since(
                "heading_block",
                1,
                line.len(),
                1 + inlines.len(),
                "parse one ATX heading block and its inline content",
                started,
            );
            blocks.push(Block::Heading { level, inlines });
            i += 1;
            continue;
        }
        if let Some((fence_ch, fence_len, info)) = scanned_open_fence(scan) {
            let started = profiler.checkpoint();
            let lang = {
                let decoded = decode_info_string(trim_unicode_ws(info));
                decoded
                    .split_whitespace()
                    .next()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            // CommonMark: up to N columns of leading indentation are removed from
            // each content line, where N is the opening fence's own indentation.
            let fence_indent = leading_spaces(line);
            // Presize the body: sum the raw byte lengths of the content lines
            // (plus one newline each) up to the closing fence. Stripping the
            // fence indent only shrinks lines, so this over-estimates at
            // most; capacity is invisible to the collected bytes.
            let mut body_bytes = 0usize;
            {
                let mut scan = i + 1;
                while scan < lines.len() && !is_close_fence(lines[scan], fence_ch, fence_len) {
                    body_bytes += lines[scan].len() + 1;
                    scan += 1;
                }
            }
            let mut code = String::with_capacity(body_bytes);
            i += 1;
            while i < lines.len() {
                if is_close_fence(lines[i], fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                code.push_str(
                    profiler
                        .literal_tabs
                        .literal(strip_fence_indent(lines[i], fence_indent))
                        .as_ref(),
                );
                code.push('\n');
                i += 1;
            }
            profiler.record_since(
                "fenced_code_block",
                1,
                code.len(),
                usize::from(lang.is_some()) + 1,
                "parse one fenced code block body and language info",
                started,
            );
            if lang.as_deref() == Some("math") {
                blocks.push(Block::MathBlock(code.trim_end_matches('\n').to_string()));
            } else {
                blocks.push(Block::CodeBlock { lang, code });
            }
            continue;
        }
        if !force_paragraph && let Some(start) = math_block_start(line) {
            let started = profiler.checkpoint();
            let used = math_block_extent(&lines[i..], start);
            let multiline = matches!(start, MathBlockStart::Multiline(_));
            let mut code = match start {
                MathBlockStart::SingleLine(content) => content.to_owned(),
                MathBlockStart::Multiline(initial) => {
                    let mut code = String::new();
                    if !initial.is_empty() {
                        code.push_str(initial);
                        code.push('\n');
                    }
                    for line in &lines[i + 1..i + used] {
                        if let Some(inner) = math_block_close(line) {
                            if !inner.is_empty() {
                                code.push_str(profiler.literal_tabs.literal(inner).as_ref());
                                code.push('\n');
                            }
                        } else {
                            code.push_str(profiler.literal_tabs.literal(line).as_ref());
                            code.push('\n');
                        }
                    }
                    code
                }
            };
            profiler.record_since(
                "math_block",
                used,
                code.len(),
                1,
                if multiline {
                    "parse one multi-line math block"
                } else {
                    "parse one single-line math block"
                },
                started,
            );
            if multiline {
                code.truncate(code.trim_end_matches('\n').len());
            }
            blocks.push(Block::MathBlock(code));
            i += used;
            continue;
        }
        if !force_paragraph && scanned_indented_code_start(scan) {
            let started = profiler.checkpoint();
            let (code, used) = parse_indented_code(&lines[i..], &profiler.literal_tabs);
            profiler.record_since(
                "indented_code_block",
                used,
                code.len(),
                1,
                "parse one indented code block",
                started,
            );
            blocks.push(Block::CodeBlock { lang: None, code });
            i += used;
            continue;
        }
        if (!force_paragraph
            || (after_reference && i == 0 && allow_paragraph_extensions && scan.indent <= 3))
            && let Some((id, content)) = scan_footnote_definition(line)
        {
            return Some((i, BlockContainer::Footnote { id, content }));
        }
        if scanned_blockquote_start(scan) {
            return Some((i, BlockContainer::Quote));
        }
        if !force_paragraph && let Some(end_cond) = scanned_html_block_kind(scan) {
            let started = profiler.checkpoint();
            let start = i;
            i = html_block_end(lines, i, end_cond, |l| *l);
            let html = if lines[start..i]
                .iter()
                .any(|line| profiler.literal_tabs.contains_complete(line))
            {
                let checkpoint = profiler.destination_checkpoint();
                let literal: Vec<_> = lines[start..i]
                    .iter()
                    .map(|line| profiler.literal_tabs.literal(line))
                    .collect();
                for (copy, original) in literal.iter().zip(&lines[start..i]) {
                    if let std::borrow::Cow::Owned(_) = copy {
                        profiler.destination_suffix(copy.as_ref(), original);
                    }
                }
                let literal_refs: Vec<_> = literal.iter().map(|line| line.as_ref()).collect();
                let html = literal_refs.join("\n");
                if let Some(tracker) = &mut profiler.destinations {
                    tracker.block_html(&html, &literal_refs);
                }
                profiler.destination_restore(checkpoint);
                html
            } else {
                let html = lines[start..i].join("\n");
                if let Some(tracker) = &mut profiler.destinations {
                    tracker.block_html(&html, &lines[start..i]);
                }
                html
            };
            profiler.record_since(
                "html_block",
                i - start,
                html.len(),
                1,
                "parse one raw HTML block",
                started,
            );
            blocks.push(Block::HtmlBlock(html));
            continue;
        }
        if allow_paragraph_extensions
            && i + 1 < lines.len()
            && profiler
                .lazy_line_padding
                .table_candidate(line, lines[i + 1])
            && is_table_row_source(line)
            && let Some(align) = validated_table_delimiter_alignments(lines[i + 1])
        {
            let started = profiler.checkpoint();
            if let Some((table, extent)) = parse_table_profiled(&lines[i..], refs, profiler, align)
            {
                let used = extent.lines;
                profiler.record_since(
                    "table_block",
                    used,
                    if profiler.enabled {
                        lines[i..i + used].iter().map(|line| line.len()).sum()
                    } else {
                        0
                    },
                    if profiler.enabled {
                        1 + table.head.len() + table.rows.iter().map(Vec::len).sum::<usize>()
                    } else {
                        0
                    },
                    "parse one pipe table block including aligned cells",
                    started,
                );
                blocks.push(Block::Table(table));
                i += used;
                table_padding_fallback = extent.padding_exhausted;
                continue;
            }
        }
        if !force_paragraph && let Some(marker) = scanned_list_marker(scan) {
            return Some((i, BlockContainer::List(marker)));
        }
        if allow_paragraph_extensions
            && profiler.profile == Profile::GfmPlus
            && let Some((dl, used)) = parse_definition_list_profiled(&lines[i..], refs, profiler)
        {
            let started = profiler.checkpoint();
            profiler.record_since(
                "definition_list_block",
                used,
                if profiler.enabled {
                    lines[i..i + used].iter().map(|line| line.len()).sum()
                } else {
                    0
                },
                1,
                "parse one definition list block",
                started,
            );
            blocks.push(dl);
            i += used;
            continue;
        }
        // Paragraph: collect until a blank line or the start of another block.
        let start = i;
        while i < lines.len() {
            let line = lines[i];
            if no_indent_paragraph_loop_fast_path(line, i > start) {
                i += 1;
                continue;
            }
            let trimmed = trim_space_tab(line);
            if trimmed.is_empty() {
                break;
            }
            let scan = BlockStartScan::new(line, trimmed);
            if i > start
                && let Some(level) = scanned_setext_underline(scan)
            {
                let started = profiler.checkpoint();
                let (inlines, text_len, handoff_allocations) =
                    parse_lines_as_inlines(&lines[start..i], refs, profiler);
                profiler.record_since(
                    "setext_heading_block",
                    i - start + 1,
                    text_len,
                    handoff_allocations + 1 + inlines.len(),
                    "parse one setext heading and its inline content",
                    started,
                );
                blocks.push(Block::Heading { level, inlines });
                i += 1;
                continue 'blocks;
            }
            if scanned_paragraph_interrupt(scan) {
                break;
            }
            i += 1;
        }
        let started = profiler.checkpoint();
        let (inlines, text_len, handoff_allocations) =
            parse_lines_as_inlines(&lines[start..i], refs, profiler);
        profiler.record_since(
            "paragraph_block",
            i - start,
            text_len,
            handoff_allocations + 1 + inlines.len(),
            "parse one paragraph block and its inline content",
            started,
        );
        blocks.push(Block::Paragraph(inlines));
    }
    if let Some(start) = block_start
        && let Some(spans) = &mut profiler.block_spans
    {
        spans.record(start + source_line_offset, i + source_line_offset);
    }
    None
}

fn no_indent_paragraph_loop_fast_path(line: &str, open_paragraph: bool) -> bool {
    let Some((&first, bytes)) = line.as_bytes().split_first() else {
        return false;
    };

    match first {
        b' ' | b'\t' | b'#' | b'>' | b'<' | b'`' | b'~' | b'=' | b'-' | b'*' | b'_' | b'+' => false,
        b'0'..=b'9' => open_paragraph && !no_indent_ordered_list_interrupt_candidate(first, bytes),
        _ => true,
    }
}

fn no_indent_ordered_list_interrupt_candidate(first_digit: u8, rest: &[u8]) -> bool {
    let mut digits = 1usize;
    let mut start = u64::from(first_digit - b'0');
    while let Some(&byte) = rest.get(digits - 1)
        && byte.is_ascii_digit()
    {
        digits += 1;
        if digits > 9 {
            return false;
        }
        start = start * 10 + u64::from(byte - b'0');
    }
    if start != 1 {
        return false;
    }
    let Some((&marker, after_marker)) = rest.get(digits - 1..).and_then(|tail| tail.split_first())
    else {
        return false;
    };
    matches!(marker, b'.' | b')')
        && after_marker
            .first()
            .is_none_or(|byte| matches!(byte, b' ' | b'\t'))
}

fn parse_lines_as_inlines(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> (Vec<Inline>, usize, usize) {
    if lines
        .iter()
        .any(|line| profiler.literal_tabs.contains_complete(line))
    {
        // Block ownership has already consumed structural columns. Recover
        // the remaining source tabs before code/HTML/math consume their opaque
        // inline contents. Apply lazy/outer trimming on the original views so
        // copied buffers cannot lose their container-padding provenance.
        let checkpoint = profiler.destination_checkpoint();
        let views: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                inline_source_line(
                    line,
                    index == 0,
                    index + 1 == lines.len(),
                    &profiler.lazy_line_padding,
                )
            })
            .collect();
        let literal: Vec<_> = views
            .iter()
            .map(|line| profiler.literal_tabs.literal(line))
            .collect();
        for (copy, original) in literal.iter().zip(&views) {
            if let std::borrow::Cow::Owned(_) = copy {
                profiler.destination_suffix(copy.as_ref(), original);
            }
        }
        let literal_refs: Vec<_> = literal.iter().map(|line| line.as_ref()).collect();
        // These views contain real tabs, not registered expanded intervals;
        // re-entry takes the ordinary path without another reconstruction.
        let parsed = parse_lines_as_inlines(&literal_refs, refs, profiler);
        profiler.destination_restore(checkpoint);
        return parsed;
    }
    match lines {
        [] => (Vec::new(), 0, 0),
        [line] => {
            let trimmed = line
                .trim_start_matches([' ', '\t'])
                .trim_end_matches([' ', '\t']);
            (
                parse_inlines_with_refs_profiled(trimmed, refs, profiler),
                line.len(),
                0,
            )
        }
        _ => {
            let started = profiler.checkpoint();
            let scan = scan_multiline_inline_lines(lines);
            if !scan.needs_full_parse
                && !profiler
                    .destinations
                    .as_ref()
                    .is_some_and(destinations::DestinationTracker::reading_enabled)
            {
                let (inlines, char_count) =
                    plain_multiline_inline_fast_path(lines, profiler.enabled);
                profiler.record_since(
                    "inline_parse",
                    char_count,
                    scan.byte_len,
                    inlines.len(),
                    INLINE_PARSE_NOTES,
                    started,
                );
                return (inlines, scan.byte_len, 0);
            }
            let chars =
                collect_inline_chars_from_lines(lines, scan.byte_len, &profiler.lazy_line_padding);
            if let Some(tracker) = &mut profiler.destinations {
                tracker.push_chars_lines(&chars, lines, &profiler.lazy_line_padding);
            }
            let parsed = parse_inlines_chars_with_refs_profiled(
                &chars,
                scan.byte_len,
                refs,
                InlineContext::Prose,
                profiler,
                started,
            );
            if let Some(tracker) = &mut profiler.destinations {
                tracker.pop_chars();
            }
            profiler.inline_limit_diagnostic(lines, profiler.inline_work.limit);
            (parsed, scan.byte_len, 0)
        }
    }
}

struct MultilineInlineScan {
    byte_len: usize,
    needs_full_parse: bool,
}

fn scan_multiline_inline_lines(lines: &[&str]) -> MultilineInlineScan {
    let mut byte_len = lines.len().saturating_sub(1);
    let mut needs_full_parse = false;
    for line in lines {
        byte_len += line.len();
        if !needs_full_parse && inline_text_needs_full_parse(line) {
            needs_full_parse = true;
        }
    }
    MultilineInlineScan {
        byte_len,
        needs_full_parse,
    }
}

fn plain_multiline_inline_fast_path(lines: &[&str], count_chars: bool) -> (Vec<Inline>, usize) {
    let mut out = Vec::with_capacity(lines.len().saturating_mul(2).saturating_sub(1));
    let mut char_count = if count_chars {
        lines.len().saturating_sub(1)
    } else {
        0
    };
    for (idx, line) in lines.iter().enumerate() {
        let trimmed_start = line.trim_start_matches([' ', '\t']);
        if count_chars {
            char_count += trimmed_start.chars().count();
        }
        let is_last = idx + 1 == lines.len();
        let hard = line.ends_with("  ") || line.ends_with('\\');
        let text = if is_last {
            trimmed_start.trim_end_matches([' ', '\t'])
        } else {
            trimmed_start.trim_end_matches(' ')
        };
        push_inline_text(&mut out, text);
        if !is_last {
            out.push(if hard {
                Inline::HardBreak
            } else {
                Inline::SoftBreak
            });
        }
    }
    (out, char_count)
}

fn collect_inline_chars_from_lines(
    lines: &[&str],
    byte_len: usize,
    padding: &LazyLinePadding,
) -> Vec<char> {
    let mut chars = Vec::with_capacity(byte_len);
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            chars.push('\n');
        }
        chars.extend(inline_source_line(line, idx == 0, idx + 1 == lines.len(), padding).chars());
    }
    chars
}

// Prose's newline tokenizer skips continuation whitespace. Code, math and HTML
// consume their literal contents before that branch, so only container-owned
// padding and the paragraph's outer whitespace may be stripped here. Source
// tracking must use precisely the same borrowed view.
fn inline_source_line<'a>(
    line: &'a str,
    first: bool,
    last: bool,
    padding: &LazyLinePadding,
) -> &'a str {
    let line = if first || padding.contains(line.as_ptr() as usize) {
        trim_start_space_tab(line)
    } else {
        line
    };
    if last { trim_end_space_tab(line) } else { line }
}

fn collect_inline_chars_from_text(text: &str) -> Vec<char> {
    let mut chars = Vec::with_capacity(text.len());
    let mut source = text.chars().peekable();
    while let Some(ch) = source.next() {
        if ch == '\r' {
            if source.peek() == Some(&'\n') {
                let _ = source.next();
            }
            chars.push('\n');
        } else {
            chars.push(ch);
        }
    }
    chars
}

fn skip_spaces_or_newline(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i] == ' ' || chars[*i] == '\t' || chars[*i] == '\n') {
        *i += 1;
    }
}

#[derive(Clone, Copy)]
enum ReferencePhase {
    Label,
    Colon,
    DestinationStart,
    AngleDestination,
    BareDestination,
    AfterDestination { separated: bool },
    NextLineTitle,
    Title { close: char },
    AfterTitle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReferenceProgress {
    Pending,
    Destination,
    Title,
}

/// Locate a definition without repeatedly joining and parsing its prefixes.
/// The same constant-size state follows reference candidates while containers
/// are collected. Only a completed definition is allocated and decoded by the
/// ordinary label/destination/title grammar.
///
/// Labels stop after 999 source characters, destinations cannot cross a line,
/// and titles stop at their first unescaped closing delimiter (or an invalid
/// open parenthesis). A later candidate's title opener therefore also ends an
/// earlier scan using that delimiter; failed candidates cannot each rescan an
/// arbitrarily long common suffix. Container observation visits each line once.
struct ReferenceDefinitionScan {
    phase: ReferencePhase,
    lines: usize,
    label_chars: usize,
    label_has_text: bool,
    escaped: bool,
    paren_depth: usize,
    title_saw_newline: bool,
}

impl ReferenceDefinitionScan {
    fn new() -> Self {
        Self {
            phase: ReferencePhase::Label,
            lines: 0,
            label_chars: 0,
            label_has_text: false,
            escaped: false,
            paren_depth: 0,
            title_saw_newline: false,
        }
    }

    fn line(&mut self, line: &str) -> Option<ReferenceProgress> {
        if is_blank_line(line) {
            return None;
        }
        if self.lines > 0 {
            // A reference belongs to one paragraph. Its unfinished label,
            // destination or title cannot consume a heading, fence or other
            // block that terminates that paragraph. Hanging indentation stays
            // valid, exactly as in ordinary paragraph continuation.
            let scan = BlockStartScan::new(line, trim_space_tab(line));
            if scanned_paragraph_interrupt(scan) || scanned_setext_underline(scan).is_some() {
                return None;
            }
        }
        let line = if self.lines == 0 {
            if leading_spaces(line) > 3 {
                return None;
            }
            trim_start_space_tab(line).strip_prefix('[')?
        } else {
            line
        };
        self.lines += 1;
        for ch in line.chars() {
            match self.phase {
                ReferencePhase::Label => {
                    if !self.escaped && ch == ']' {
                        if !self.label_has_text {
                            return None;
                        }
                        self.phase = ReferencePhase::Colon;
                        continue;
                    }
                    if !self.escaped && ch == '[' {
                        return None;
                    }
                    self.label_chars += 1;
                    if self.label_chars > MAX_REFERENCE_LABEL_LEN {
                        return None;
                    }
                    self.label_has_text |= !is_reference_label_whitespace(ch);
                    self.escaped = !self.escaped && ch == '\\';
                }
                ReferencePhase::Colon => {
                    if ch != ':' {
                        return None;
                    }
                    self.phase = ReferencePhase::DestinationStart;
                }
                ReferencePhase::DestinationStart => match ch {
                    ' ' | '\t' => {}
                    '<' => self.phase = ReferencePhase::AngleDestination,
                    ')' => return None,
                    ch if ch.is_ascii_control() => return None,
                    _ => {
                        self.phase = ReferencePhase::BareDestination;
                        self.paren_depth = usize::from(ch == '(');
                        self.escaped = ch == '\\';
                    }
                },
                ReferencePhase::AngleDestination | ReferencePhase::BareDestination => {
                    if self.escaped {
                        self.escaped = false;
                        if is_ascii_punct(ch) {
                            continue;
                        }
                    }
                    match (self.phase, ch) {
                        (_, '\\') => self.escaped = true,
                        (ReferencePhase::AngleDestination, '<') => return None,
                        (ReferencePhase::AngleDestination, '>') => {
                            self.phase = ReferencePhase::AfterDestination { separated: false };
                        }
                        (ReferencePhase::AngleDestination, _) => {}
                        (_, ' ' | '\t' | '\r') if self.paren_depth == 0 => {
                            self.phase = ReferencePhase::AfterDestination { separated: true };
                        }
                        (_, '(') => self.paren_depth += 1,
                        (_, ')') if self.paren_depth > 0 => self.paren_depth -= 1,
                        (_, ')') => return None,
                        (_, ch) if ch.is_ascii_control() || ch == ' ' => return None,
                        _ => {}
                    }
                }
                ReferencePhase::AfterDestination { .. } | ReferencePhase::NextLineTitle => {
                    if matches!(ch, ' ' | '\t') {
                        if matches!(self.phase, ReferencePhase::AfterDestination { .. }) {
                            self.phase = ReferencePhase::AfterDestination { separated: true };
                        }
                        continue;
                    }
                    if matches!(
                        self.phase,
                        ReferencePhase::AfterDestination { separated: false }
                    ) {
                        return None;
                    }
                    let close = match ch {
                        '"' | '\'' => ch,
                        '(' => ')',
                        _ => return None,
                    };
                    self.phase = ReferencePhase::Title { close };
                    self.escaped = false;
                    self.title_saw_newline = false;
                }
                ReferencePhase::Title { close } => {
                    if self.escaped {
                        self.escaped = false;
                        if is_ascii_punct(ch) {
                            self.title_saw_newline = false;
                            continue;
                        }
                    }
                    if ch == close {
                        self.phase = ReferencePhase::AfterTitle;
                    } else if ch == '(' && close == ')' {
                        return None;
                    } else {
                        if !is_space_or_tab(ch) {
                            self.title_saw_newline = false;
                        }
                        self.escaped = ch == '\\';
                    }
                }
                ReferencePhase::AfterTitle => {
                    if !matches!(ch, ' ' | '\t') {
                        return None;
                    }
                }
            }
        }
        self.escaped = false;
        match self.phase {
            ReferencePhase::Label => {
                // A physical line ending is also one source label character.
                self.label_chars += 1;
                (self.label_chars <= MAX_REFERENCE_LABEL_LEN).then_some(ReferenceProgress::Pending)
            }
            ReferencePhase::DestinationStart => Some(ReferenceProgress::Pending),
            ReferencePhase::BareDestination if self.paren_depth != 0 => None,
            ReferencePhase::BareDestination | ReferencePhase::AfterDestination { .. } => {
                self.phase = ReferencePhase::NextLineTitle;
                Some(ReferenceProgress::Destination)
            }
            ReferencePhase::Title { .. } if !self.title_saw_newline => {
                self.title_saw_newline = true;
                Some(ReferenceProgress::Pending)
            }
            ReferencePhase::AfterTitle => Some(ReferenceProgress::Title),
            _ => None,
        }
    }
}

fn parse_multiline_reference_definition(lines: &[&str]) -> Option<(String, LinkReference, usize)> {
    parse_multiline_reference_definition_in_paragraph(lines, false)
}

fn parse_multiline_reference_definition_in_paragraph(
    lines: &[&str],
    continuation: bool,
) -> Option<(String, LinkReference, usize)> {
    let first = *lines.first()?;
    // A leading definition prefix has already opened a paragraph. Its next
    // definition may have hanging indentation, just like its visible prose;
    // at a real block boundary four columns still mean literal code. Borrow
    // the semantic view only here so trackers keep the original source rows.
    let first = if continuation {
        trim_start_space_tab(first)
    } else {
        first
    };
    if leading_spaces(first) > 3 || !trim_start_space_tab(first).starts_with('[') {
        return None;
    }

    // Keep the common one-line definition and next-line title fast paths.
    if let Some((label, reference)) = parse_reference_definition(first) {
        if reference.title.is_some() {
            return Some((label, reference, 1));
        }
        let Some(next) = lines.get(1) else {
            return Some((label, reference, 1));
        };
        if let Some(title) = parse_reference_title_line(next) {
            return Some((
                label,
                LinkReference {
                    dest: reference.dest,
                    title: Some(title),
                    source: None,
                },
                2,
            ));
        }
        if !trim_start_space_tab(next).starts_with(['"', '\'', '(']) {
            return Some((label, reference, 1));
        }
    }

    let mut scan = ReferenceDefinitionScan::new();
    let mut accepted = None;
    for (index, line) in lines.iter().enumerate() {
        match scan.line(if index == 0 { first } else { line }) {
            Some(ReferenceProgress::Pending) => {}
            Some(ReferenceProgress::Destination) => accepted = Some(index + 1),
            Some(ReferenceProgress::Title) => {
                accepted = Some(index + 1);
                break;
            }
            None => break,
        }
    }
    let used = accepted?;
    let joined = lines[..used].join("\n");
    let (label, reference) = parse_reference_definition(trim_start_space_tab(&joined))?;
    Some((label, reference, used))
}

fn parse_reference_definition(line: &str) -> Option<(String, LinkReference)> {
    if let Some(reference) = parse_simple_ascii_reference_definition(line) {
        return Some(reference);
    }

    if leading_spaces(line) > 3 {
        return None;
    }
    let t = trim_start_space_tab(line);
    let chars: Vec<char> = t.chars().collect();
    if chars.first() != Some(&'[') {
        return None;
    }
    let close = find_closing_bracket(&chars, 0)?;
    if chars.get(close + 1) != Some(&':') {
        return None;
    }
    let label = normalize_reference_label_chars(&chars[1..close])?;
    let mut i = close + 2;
    skip_spaces_or_newline(&chars, &mut i);
    if i >= chars.len() {
        return None;
    }

    let dest = parse_link_destination(&chars, &mut i)?;

    let spaces_start = i;
    skip_spaces_or_newline(&chars, &mut i);
    let title = if i >= chars.len() {
        None
    } else {
        if i == spaces_start {
            return None;
        }
        let title = parse_link_title(&chars, &mut i)?;
        skip_spaces(&chars, &mut i);
        if i != chars.len() {
            return None;
        }
        Some(title)
    };

    Some((
        label,
        LinkReference {
            dest,
            title,
            source: None,
        },
    ))
}

fn parse_reference_title_line(line: &str) -> Option<String> {
    if let Some(title) = parse_simple_ascii_reference_title_line(line) {
        return Some(title);
    }

    let t = trim_start_space_tab(line);
    if t.is_empty() {
        return None;
    }
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0usize;
    let title = parse_link_title(&chars, &mut i)?;
    skip_spaces(&chars, &mut i);
    (i == chars.len()).then_some(title)
}

fn parse_simple_ascii_reference_definition(line: &str) -> Option<(String, LinkReference)> {
    if leading_spaces(line) > 3 || !line.is_ascii() || line.contains('&') || line.contains('\\') {
        return None;
    }
    let t = trim_start_space_tab(line);
    let bytes = t.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }

    let close = bytes.iter().position(|&byte| byte == b']')?;
    let label = normalize_simple_ascii_reference_label(&t[1..close])?;
    if bytes.get(close + 1) != Some(&b':') {
        return None;
    }
    let mut i = close + 2;
    skip_ascii_spaces(bytes, &mut i);
    if i >= bytes.len() {
        return None;
    }

    let dest = if bytes[i] == b'<' {
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != b'>' {
            if bytes[i] == b'<' {
                return None;
            }
            i += 1;
        }
        if i >= bytes.len() || i == start {
            return None;
        }
        let dest = t[start..i].to_string();
        i += 1;
        dest
    } else {
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            // The general destination parser owns parenthesis balance and
            // rejects controls. Only a leading '<' selects the angle form;
            // an interior '<' is ordinary destination text in either parser.
            if matches!(bytes[i], b'(' | b')') || bytes[i].is_ascii_control() {
                return None;
            }
            i += 1;
        }
        if i == start {
            return None;
        }
        t[start..i].to_string()
    };

    let spaces_start = i;
    skip_ascii_spaces(bytes, &mut i);
    let title = if i >= bytes.len() {
        None
    } else {
        if i == spaces_start {
            return None;
        }
        let close_ch = match bytes[i] {
            b'"' => b'"',
            b'\'' => b'\'',
            b'(' => b')',
            _ => return None,
        };
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != close_ch {
            if bytes[i] == b'\\' || (close_ch == b')' && bytes[i] == b'(') {
                return None;
            }
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let title = t[start..i].to_string();
        i += 1;
        skip_ascii_spaces(bytes, &mut i);
        if i != bytes.len() {
            return None;
        }
        Some(title)
    };

    Some((
        label,
        LinkReference {
            dest,
            title,
            source: None,
        },
    ))
}

fn parse_simple_ascii_reference_title_line(line: &str) -> Option<String> {
    if !line.is_ascii() || line.contains('&') {
        return None;
    }
    let t = trim_start_space_tab(line);
    if t.is_empty() {
        return None;
    }
    let bytes = t.as_bytes();
    let close_ch = match bytes.first().copied()? {
        b'"' => b'"',
        b'\'' => b'\'',
        b'(' => b')',
        _ => return None,
    };
    let mut i = 1usize;
    let start = i;
    while i < bytes.len() && bytes[i] != close_ch {
        if bytes[i] == b'\\' || (close_ch == b')' && bytes[i] == b'(') {
            return None;
        }
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let title = t[start..i].to_string();
    i += 1;
    skip_ascii_spaces(bytes, &mut i);
    (i == bytes.len()).then_some(title)
}

fn normalize_simple_ascii_reference_label(label: &str) -> Option<String> {
    if label.len() > MAX_REFERENCE_LABEL_LEN {
        return None;
    }
    if label.as_bytes().iter().any(|&byte| {
        matches!(byte, b'[' | b']' | b'\\')
            || !byte.is_ascii()
            || (byte.is_ascii_whitespace() && !matches!(byte, b' ' | b'\t'))
    }) {
        return None;
    }
    let trimmed = trim_space_tab(label);
    if trimmed.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(trimmed.len());
    let mut pending_space = false;
    for byte in trimmed.bytes() {
        if matches!(byte, b' ' | b'\t') {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        out.push(char::from(byte.to_ascii_lowercase()));
        pending_space = false;
    }
    Some(out)
}

fn skip_ascii_spaces(bytes: &[u8], i: &mut usize) {
    while bytes
        .get(*i)
        .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
    {
        *i += 1;
    }
}

// ---- block detectors --------------------------------------------------------

fn atx_heading(line: &str) -> Option<(u8, &str)> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    atx_heading_after_indent(&line[indent..])
}

fn atx_heading_after_indent(t: &str) -> Option<(u8, &str)> {
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &t[hashes..];
    if !rest.is_empty() && !starts_space_or_tab(rest) {
        return None; // `#text` is not a heading
    }
    let content = atx_heading_content(rest);
    Some((hashes as u8, content))
}

fn atx_heading_content(rest: &str) -> &str {
    let raw = trim_end_space_tab(rest);
    let bytes = raw.as_bytes();
    let mut hash_start = bytes.len();
    while hash_start > 0 && bytes[hash_start - 1] == b'#' {
        hash_start -= 1;
    }

    if hash_start < bytes.len() && hash_start > 0 && is_space_or_tab_byte(bytes[hash_start - 1]) {
        return trim_space_tab(&raw[..hash_start]);
    }

    trim_space_tab(raw)
}

fn setext_underline(line: &str) -> Option<u8> {
    if leading_spaces(line) > 3 {
        return None;
    }
    setext_underline_trimmed(trim_space_tab(line))
}

fn setext_underline_trimmed(t: &str) -> Option<u8> {
    let first = t.chars().next()?;
    let level = match first {
        '=' => 1,
        '-' => 2,
        _ => return None,
    };
    let marker_len = t.chars().take_while(|&c| c == first).count();
    if marker_len > 0 && t[marker_len..].chars().all(is_space_or_tab) {
        Some(level)
    } else {
        None
    }
}

fn is_thematic_break(line: &str) -> bool {
    if leading_spaces(line) > 3 {
        return false;
    }
    thematic_break_trimmed(trim_space_tab(line))
}

fn thematic_break_trimmed(t: &str) -> bool {
    if t.len() < 3 {
        return false;
    }
    for ch in ['-', '*', '_'] {
        if t.chars().all(|c| c == ch || c == ' ' || c == '\t')
            && t.chars().filter(|&c| c == ch).count() >= 3
        {
            return true;
        }
    }
    false
}

fn open_fence(line: &str) -> Option<(char, usize, &str)> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    open_fence_after_indent(&line[indent..])
}

fn open_fence_after_indent(t: &str) -> Option<(char, usize, &str)> {
    let marker = match t.as_bytes().first().copied()? {
        b'`' => b'`',
        b'~' => b'~',
        _ => return None,
    };
    let n = t.bytes().take_while(|&byte| byte == marker).count();
    if n < 3 {
        return None;
    }
    let info = &t[n..];
    if marker == b'`' && info.contains('`') {
        return None;
    }
    Some((marker as char, n, info))
}

fn decode_info_string(info: &str) -> String {
    let chars: Vec<char> = info.chars().collect();
    let mut out = String::with_capacity(info.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && is_ascii_punct(chars[i + 1]) {
            out.push(chars[i + 1]);
            i += 2;
        } else if chars[i] == '&' {
            if let Some((decoded, next)) = parse_character_reference(&chars, i) {
                out.push_str(&decoded);
                i = next;
            } else {
                out.push('&');
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn is_close_fence(line: &str, ch: char, len: usize) -> bool {
    let indent = leading_spaces(line);
    if indent > 3 {
        return false;
    }
    let t = &line[indent..];
    let marker_len = t.chars().take_while(|&c| c == ch).count();
    marker_len >= len && t[marker_len..].chars().all(is_space_or_tab)
}

#[derive(Clone, Copy)]
enum MathBlockStart<'a> {
    SingleLine(&'a str),
    Multiline(&'a str),
}

/// Display-math delimiters are shared by AST assembly, reference collection,
/// table admission, and container ownership. A marker in paragraph text is
/// inline syntax; callers decide whether this line is at a block boundary.
fn math_block_start(line: &str) -> Option<MathBlockStart<'_>> {
    if leading_spaces(line) >= 4 {
        return None;
    }
    let after = trim_unicode_ws(line).strip_prefix("$$")?;
    if let Some(content) = after.strip_suffix("$$") {
        Some(MathBlockStart::SingleLine(trim_unicode_ws(content)))
    } else if !after.contains("$$") {
        Some(MathBlockStart::Multiline(trim_unicode_ws(after)))
    } else {
        None
    }
}

fn math_block_close(line: &str) -> Option<&str> {
    trim_unicode_ws(line)
        .strip_suffix("$$")
        .map(trim_end_unicode_ws)
}

fn math_block_extent(lines: &[&str], start: MathBlockStart<'_>) -> usize {
    if matches!(start, MathBlockStart::SingleLine(_)) {
        return 1;
    }
    lines[1..]
        .iter()
        .position(|line| math_block_close(line).is_some())
        .map_or(lines.len(), |index| index + 2)
}

fn indented_code_start(line: &str) -> bool {
    leading_spaces(line) >= 4
}

fn parse_indented_code(lines: &[&str], tabs: &LiteralTabs) -> (String, usize) {
    let used = indented_code_extent(lines, |line| *line);
    // Presize the body from the extent: raw byte lengths plus one newline per
    // line. Each line drops at most four leading columns, including internal
    // blanks whose remaining whitespace is literal code, so the estimate never
    // under-grows; capacity is invisible to the collected bytes.
    let body_bytes = lines
        .iter()
        .take(used)
        .map(|line| line.len() + 1)
        .sum::<usize>();
    let mut code = String::with_capacity(body_bytes);
    for line in lines.iter().take(used) {
        code.push_str(tabs.literal(strip_n(line, 4)).as_ref());
        code.push('\n');
    }
    (code, used)
}

fn indented_code_extent<T>(lines: &[T], text: impl Fn(&T) -> &str) -> usize {
    let mut i = 0usize;
    while i < lines.len() {
        let line = text(&lines[i]);
        if is_blank_line(line) {
            let mut next = i + 1;
            while next < lines.len() && is_blank_line(text(&lines[next])) {
                next += 1;
            }
            if next >= lines.len() || !indented_code_start(text(&lines[next])) {
                break;
            }
            // This whole blank run belongs to the following code chunk. Skip
            // it once instead of rescanning its suffix for every blank line.
            i = next;
            continue;
        }
        if !indented_code_start(line) {
            break;
        }
        i += 1;
    }
    i
}

/// The content of a `>`-quoted line with the marker and one optional following
/// space removed, borrowed from the input (no allocation).
fn strip_blockquote_marker(line: &str) -> std::borrow::Cow<'_, str> {
    let Some(marker) = blockquote_marker_offset(line) else {
        return std::borrow::Cow::Borrowed(line);
    };
    let rest = &line[marker + 1..];
    if let Some(after_tab) = rest.strip_prefix('\t') {
        let col = marker + 1;
        let tab_width = 4 - (col % 4);
        let spaces_left = tab_width - 1;
        let expanded = expand_leading_tabs_with_col(after_tab, col + tab_width);
        let mut s = String::with_capacity(spaces_left + expanded.len());
        for _ in 0..spaces_left {
            s.push(' ');
        }
        s.push_str(expanded.as_ref());
        std::borrow::Cow::Owned(s)
    } else {
        std::borrow::Cow::Borrowed(rest.strip_prefix(' ').unwrap_or(rest))
    }
}

fn blockquote_marker_offset(line: &str) -> Option<usize> {
    let indent = leading_spaces(line);
    (indent <= 3 && line.as_bytes().get(indent) == Some(&b'>')).then_some(indent)
}

fn blockquote_marker_start(line: &str) -> bool {
    blockquote_marker_offset(line).is_some()
}

/// Strip one blockquote container, keeping exactly its marked lines and lazy
/// continuations of an open paragraph. The current leaf block, rather than the
/// previous physical line, owns laziness: code/HTML bodies and completed blocks
/// must not capture unquoted prose or reference definitions.
///
/// Both semantic parsing and reference collection use this split. Copied tab
/// expansion and escaped lazy markers retain their original source coordinates.
fn split_blockquote_lines_tracked<'a>(
    profile: Profile,
    lines: &[&'a str],
    mut tracker: Option<&mut destinations::DestinationTracker>,
    padding: &mut LazyLinePadding,
    mut tabs: Option<&mut LiteralTabs>,
) -> (Vec<std::borrow::Cow<'a, str>>, usize) {
    let mut inner = Vec::new();
    let mut tail = ContainerTail::new(profile);
    let mut used = 0;
    for &line in lines {
        let stripped = if blockquote_marker_start(line) {
            let stripped = strip_blockquote_marker(line);
            if let std::borrow::Cow::Owned(copied) = &stripped
                && let Some(tracker) = &mut tracker
            {
                tracker.map_suffix(copied, line);
            }
            stripped
        } else if tail.can_continue_lazily(line) {
            let lazy = tail.lazy_line(line);
            padding.record(lazy.as_ref());
            if let std::borrow::Cow::Owned(copied) = &lazy
                && let Some(tracker) = &mut tracker
            {
                tracker.map_suffix(copied, line);
            }
            lazy
        } else {
            break;
        };
        if let std::borrow::Cow::Owned(_) = &stripped
            && let Some(tabs) = &mut tabs
        {
            if let Some(marker) = blockquote_marker_offset(line)
                && line[marker + 1..].starts_with('\t')
            {
                tabs.expanded(stripped.as_ref(), &line[marker + 1..], marker + 1, 1);
            } else {
                tabs.copied_suffix(stripped.as_ref(), line);
            }
        }
        tail.observe(stripped.as_ref(), padding);
        inner.push(stripped);
        used += 1;
    }
    (inner, used)
}

/// The end condition for a started HTML block (CommonMark block types 1-7).
#[derive(Clone, Copy)]
enum HtmlBlockEnd {
    /// Types 1-5: continue until (and including) the first line that contains
    /// one of these end markers — even across blank lines.
    Marker(&'static [&'static str]),
    /// Type 6: continue until the next blank line; can interrupt a paragraph.
    Blank,
    /// Type 7: the same end condition, but only starts at a block boundary.
    BlankNonInterrupting,
}

impl HtmlBlockEnd {
    fn interrupts_paragraph(self) -> bool {
        !matches!(self, Self::BlankNonInterrupting)
    }
}

/// Classify an HTML block start and return its end condition, or `None` when the
/// line does not begin an HTML block. Types 1-5 end at a literal closing token
/// (`-->`, `</pre>`, ...) that may sit on a later line; types 6-7 end at a blank
/// line. The previous implementation blank-terminated *every* type, which split
/// `<pre>`/comment blocks at the first blank line and emitted unterminated tags.
fn html_block_kind(line: &str) -> Option<HtmlBlockEnd> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    html_block_kind_from_block_start(&line[indent..])
}

fn html_block_kind_from_block_start(t: &str) -> Option<HtmlBlockEnd> {
    if !t.starts_with('<') {
        return None;
    }
    // Type 2: comment.
    if t.starts_with("<!--") {
        return Some(HtmlBlockEnd::Marker(&["-->"]));
    }
    // Type 5: CDATA section.
    if t.starts_with("<![CDATA[") {
        return Some(HtmlBlockEnd::Marker(&["]]>"]));
    }
    // Type 3: processing instruction.
    if t.starts_with("<?") {
        return Some(HtmlBlockEnd::Marker(&["?>"]));
    }
    // Type 4: declaration `<!` + ASCII letter (e.g. `<!DOCTYPE html>`).
    if t.starts_with("<!") {
        return if t.as_bytes().get(2).is_some_and(u8::is_ascii_alphabetic) {
            Some(HtmlBlockEnd::Marker(&[">"]))
        } else {
            None
        };
    }
    // Type 1: raw-text elements (`<script>`, `<pre>`, `<style>`, `<textarea>`).
    if let Some(markers) = html_raw_text_end_markers(t) {
        return Some(HtmlBlockEnd::Marker(markers));
    }
    // Type 6 requires a tag-name boundary, though not a complete tag. A prefix
    // such as `<div.foo>` or `<div/invalid>` must remain ordinary Markdown.
    let name = html_tag_name(t)?;
    let prefix_len = if t.starts_with("</") { 2 } else { 1 };
    let after = &t[prefix_len + name.len()..];
    if is_html_block_tag(name)
        && (matches!(after.as_bytes().first(), None | Some(b' ' | b'\t' | b'>'))
            || after.starts_with("/>"))
    {
        return Some(HtmlBlockEnd::Blank);
    }
    // Type 7 accepts a complete open/closing tag on its own line, and cannot
    // interrupt an existing paragraph. Consumers must preserve that distinction.
    html_blocks::complete_tag_line(t).then_some(HtmlBlockEnd::BlankNonInterrupting)
}

fn html_block_start(line: &str) -> bool {
    html_block_kind(line).is_some()
}

/// End markers for CommonMark type-1 raw-text HTML blocks. A start matches
/// `<name` (case-insensitive) followed by space, tab, `>`, or end of line. Any of
/// the four raw-text closing tags ends this block, regardless of its opener.
fn html_raw_text_end_markers(t: &str) -> Option<&'static [&'static str]> {
    const RAW: [&str; 4] = ["script", "pre", "style", "textarea"];
    const END: &[&str] = &["</script>", "</pre>", "</style>", "</textarea>"];
    let rest = t.strip_prefix('<')?;
    for name in RAW {
        if let Some(after) = strip_ascii_prefix_ignore_case(rest, name)
            && matches!(after.as_bytes().first(), None | Some(b' ' | b'\t' | b'>'))
        {
            return Some(END);
        }
    }
    None
}

/// Given an HTML block that starts at `start`, return the exclusive end line
/// index per its `end` condition. `text` extracts the raw text of a line.
fn html_block_end<T>(
    lines: &[T],
    start: usize,
    end: HtmlBlockEnd,
    text: impl Fn(&T) -> &str,
) -> usize {
    match end {
        HtmlBlockEnd::Marker(markers) => {
            let mut k = start;
            while k < lines.len() {
                let hit = markers
                    .iter()
                    .any(|marker| contains_ascii_ignore_case(text(&lines[k]), marker));
                k += 1;
                if hit {
                    break;
                }
            }
            k
        }
        HtmlBlockEnd::Blank | HtmlBlockEnd::BlankNonInterrupting => {
            let mut k = start + 1;
            while k < lines.len() && !is_blank_line(text(&lines[k])) {
                k += 1;
            }
            k
        }
    }
}

fn html_tag_name(t: &str) -> Option<&str> {
    let rest = t.strip_prefix("</").or_else(|| t.strip_prefix('<'))?;
    let mut end = 0usize;
    for (idx, ch) in rest.char_indices() {
        if idx == 0 && !ch.is_ascii_alphabetic() {
            return None;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 { None } else { Some(&rest[..end]) }
}

fn is_html_block_tag(name: &str) -> bool {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        is_html_block_tag_lowercase(&name.to_ascii_lowercase())
    } else {
        is_html_block_tag_lowercase(name)
    }
}

fn is_html_block_tag_lowercase(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "base"
            | "basefont"
            | "blockquote"
            | "body"
            | "caption"
            | "center"
            | "col"
            | "colgroup"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "frame"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hr"
            | "html"
            | "iframe"
            | "legend"
            | "li"
            | "link"
            | "main"
            | "menu"
            | "menuitem"
            | "nav"
            | "noframes"
            | "ol"
            | "optgroup"
            | "option"
            | "p"
            | "param"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "tr"
            | "track"
            | "ul"
    )
}

fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix = prefix.as_bytes();
    let bytes = s.as_bytes();
    if bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    if needle.len() == 1 {
        return haystack
            .iter()
            .any(|byte| byte.eq_ignore_ascii_case(&needle[0]));
    }

    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut start = 0usize;
    while start <= last_start {
        if haystack[start].eq_ignore_ascii_case(&first)
            && haystack[start..start + needle.len()].eq_ignore_ascii_case(needle)
        {
            return true;
        }
        start += 1;
    }
    false
}

fn is_definition_marker(line: &str) -> bool {
    let trimmed = trim_start_space_tab(line);
    leading_spaces(line) < 4
        && (trimmed.starts_with(": ") || trimmed.starts_with(":\t") || trimmed == ":")
}

fn strip_definition_marker(line: &str) -> &str {
    let trimmed = trim_start_space_tab(line);
    if let Some(rest) = trimmed.strip_prefix(": ") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix(":\t") {
        rest
    } else if trimmed == ":" {
        ""
    } else {
        trimmed
    }
}

/// Count term lines only when the next line actually starts a definition.
/// The block parser and malformed-reference diagnostics must agree on this
/// ownership without constructing a second inline AST during diagnostics.
fn definition_list_term_line_count(lines: &[&str]) -> Option<usize> {
    for (index, line) in lines.iter().enumerate() {
        let trimmed = trim_space_tab(line);
        let scan = BlockStartScan::new(line, trimmed);
        if trimmed.is_empty() || scanned_paragraph_interrupt(scan) {
            return None;
        }
        // An underline closes the preceding heading before a later glossary
        // term. Keep the extension's literal underline term when the colon
        // immediately follows it, e.g. "Term\n===\n: meaning".
        if index > 0
            && scanned_setext_underline(scan).is_some()
            && !lines
                .get(index + 1)
                .is_some_and(|next| is_definition_marker(next))
        {
            return None;
        }
        if is_definition_marker(line) {
            return (index > 0).then_some(index);
        }
    }
    None
}

fn parse_definition_list_profiled(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Option<(Block, usize)> {
    if lines.len() < 2 {
        return None;
    }

    let mut items: Vec<crate::ast::DefinitionItem> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let item_start = i;
        let Some(term_count) = definition_list_term_line_count(&lines[i..]) else {
            if items.is_empty() {
                return None;
            }
            break;
        };
        let terms: Vec<Vec<crate::ast::Inline>> = lines[i..i + term_count]
            .iter()
            .map(|line| parse_inlines_with_refs_profiled(trim_space_tab(line), refs, profiler))
            .collect();
        i += term_count;

        let mut definitions: Vec<Vec<crate::ast::Inline>> = Vec::new();
        while i < lines.len() && is_definition_marker(lines[i]) {
            let first_def = strip_definition_marker(lines[i]);
            let checkpoint = profiler.destination_checkpoint();
            let mut definition_lines = vec![first_def];
            i += 1;
            while i < lines.len() {
                let line = lines[i];
                let trimmed = trim_space_tab(line);
                if trimmed.is_empty() {
                    break;
                }
                let scan = BlockStartScan::new(line, trimmed);
                if scanned_paragraph_interrupt(scan) {
                    break;
                }
                if is_definition_marker(line) {
                    break;
                }
                if i + 1 < lines.len() && is_definition_marker(lines[i + 1]) {
                    break;
                }
                // Definition-list continuation indentation is container padding;
                // keep its established semantics without trimming literal lines
                // in the shared inline collector.
                definition_lines.push(trim_start_space_tab(line));
                i += 1;
            }
            let inlines = if inline_lines_need_physical_breaks(&definition_lines) {
                // An empty ':' introduces the following content; it is not a
                // leading line break in that content. Keep every subsequent
                // physical line until the ordinary inline parser owns it.
                let start = usize::from(trim_space_tab(first_def).is_empty());
                parse_lines_as_inlines(&definition_lines[start..], refs, profiler).0
            } else {
                let mut parts = profiler
                    .destinations
                    .is_some()
                    .then(|| vec![(0, first_def)]);
                let mut def_text = first_def.to_string();
                for line in &definition_lines[1..] {
                    let trimmed = trim_space_tab(line);
                    if !def_text.is_empty() {
                        def_text.push(' ');
                    }
                    if let Some(parts) = &mut parts {
                        parts.push((def_text.len(), trimmed));
                    }
                    def_text.push_str(trimmed);
                }
                if let Some(parts) = parts {
                    profiler.destination_parts(&def_text, &parts);
                }
                parse_inlines_with_refs_profiled(&def_text, refs, profiler)
            };
            definitions.push(inlines);
            profiler.destination_restore(checkpoint);
        }

        if definitions.is_empty() {
            if items.is_empty() {
                return None;
            }
            i = item_start;
            break;
        }

        items.push(crate::ast::DefinitionItem { terms, definitions });

        if i < lines.len() && trim_space_tab(lines[i]).is_empty() {
            let mut next_k = i;
            while next_k < lines.len() && trim_space_tab(lines[next_k]).is_empty() {
                next_k += 1;
            }
            if definition_list_term_line_count(&lines[next_k..]).is_some() {
                i = next_k;
            } else {
                break;
            }
        }
    }

    if items.is_empty() {
        None
    } else {
        Some((Block::DefinitionList(items), i))
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod html_block_classifier_tests {
    use super::{
        BlockStartScan, HtmlBlockEnd, atx_heading, contains_ascii_ignore_case, html_block_end,
        html_block_kind, html_raw_text_end_markers, is_html_block_tag, is_thematic_break,
        open_fence, scanned_atx_heading, scanned_open_fence, scanned_setext_underline,
        scanned_thematic_break, setext_underline, strip_ascii_prefix_ignore_case,
    };

    fn raw_marker(line: &str) -> Option<&'static [&'static str]> {
        match html_block_kind(line) {
            Some(HtmlBlockEnd::Marker(markers)) => Some(markers),
            _ => None,
        }
    }

    #[test]
    fn raw_text_html_block_starts_match_ascii_case_insensitively() {
        for opener in ["<SCRIPT type=\"module\">", "<Pre>", "<STYLE>", "<TextArea>"] {
            assert_eq!(
                raw_marker(opener),
                Some(["</script>", "</pre>", "</style>", "</textarea>"].as_slice()),
                "every type-1 block accepts any raw-text end marker: {opener}"
            );
        }
        assert!(html_raw_text_end_markers("<scripture>").is_none());
        assert!(html_raw_text_end_markers("<prelude>").is_none());
        assert!(html_raw_text_end_markers("<script/>").is_none());
        assert!(html_raw_text_end_markers("<pre\u{a0}class=x>").is_none());
    }

    #[test]
    fn raw_text_html_block_end_markers_match_ascii_case_insensitively() {
        let lines = ["<SCRIPT>", "alert(1);", "</SCRIPT>", "after"];
        let end = html_block_end(&lines, 0, HtmlBlockEnd::Marker(&["</script>"]), |line| {
            *line
        });
        assert_eq!(end, 3);

        assert!(contains_ascii_ignore_case(
            "before </SCRIPT> after",
            "</script>"
        ));
        assert!(contains_ascii_ignore_case("<![CDATA[x]]>", "]]>"));
        assert!(!contains_ascii_ignore_case("<scripture>", "</script>"));
    }

    #[test]
    fn block_level_html_tags_still_match_ascii_case_insensitively() {
        assert!(is_html_block_tag("table"));
        assert!(is_html_block_tag("TaBlE"));
        assert!(is_html_block_tag("UL"));
        assert!(!is_html_block_tag("videocustomtag"));

        assert!(matches!(
            html_block_kind("<TaBlE>"),
            Some(HtmlBlockEnd::Blank)
        ));
        assert_eq!(
            strip_ascii_prefix_ignore_case("SCRIPT type=\"module\"", "script"),
            Some(" type=\"module\"")
        );
        assert_eq!(
            strip_ascii_prefix_ignore_case("scripture", "script"),
            Some("ure")
        );
    }

    #[test]
    fn scanned_block_start_helpers_match_standalone_detectors() {
        for line in [
            "# title",
            "### title ###",
            "####### not heading",
            "  ## indented",
            "    # code",
            "```rust",
            "   ~~~ info",
            "`` bad ` info",
            "==",
            "===",
            "  ---",
            " - - - ",
            " * * * ",
            " _ _ _ ",
            "    ---",
            "plain paragraph",
            "\t``` code",
            "\t===",
        ] {
            let scan = BlockStartScan::new(line, line.trim());

            assert_eq!(scanned_atx_heading(scan), atx_heading(line), "{line:?}");
            assert_eq!(scanned_open_fence(scan), open_fence(line), "{line:?}");
            assert_eq!(
                scanned_setext_underline(scan),
                setext_underline(line),
                "{line:?}"
            );
            assert_eq!(
                scanned_thematic_break(scan),
                is_thematic_break(line),
                "{line:?}"
            );
        }
    }
}

// ---- lists ------------------------------------------------------------------

#[derive(Clone)]
struct Marker<'a> {
    indent: usize,
    ordered: bool,
    start: u64,
    marker_char: char,
    content_indent: usize,
    rest: std::borrow::Cow<'a, str>,
}

#[cfg(test)]
std::thread_local! {
    static LIST_MARKER_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn list_marker(line: &str) -> Option<Marker<'_>> {
    #[cfg(test)]
    LIST_MARKER_PROBES.with(|count| count.set(count.get().saturating_add(1)));
    let indent = leading_spaces(line);
    if indent > 3 || is_thematic_break(line) {
        return None;
    }
    let t = trim_start_space_tab(line);
    if let Some(first) = t.chars().next()
        && (first == '-' || first == '*' || first == '+')
    {
        let after_marker = &t[first.len_utf8()..];
        let marker_cols = 1usize;
        let (rest, padding) = marker_padding(after_marker, indent + marker_cols)?;
        return Some(Marker {
            indent,
            ordered: false,
            start: 1,
            marker_char: first,
            content_indent: indent + marker_cols + padding,
            rest,
        });
    }
    // Ordered: digits then `.` or `)` then space.
    let digit_len = t.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len > 0 && digit_len <= 9 {
        let digits = &t[..digit_len];
        let after = &t[digit_len..];
        if (after.starts_with('.') || after.starts_with(')'))
            && let Ok(start) = digits.parse()
            && let Some((rest, padding)) = marker_padding(&after[1..], indent + digit_len + 1)
        {
            let delim = after.chars().next()?;
            return Some(Marker {
                indent,
                ordered: true,
                start,
                marker_char: delim,
                content_indent: indent + digit_len + 1 + padding,
                rest,
            });
        }
    }
    None
}

fn marker_padding<'a>(
    after_marker: &'a str,
    column_after_marker: usize,
) -> Option<(std::borrow::Cow<'a, str>, usize)> {
    if after_marker.is_empty() {
        return Some((std::borrow::Cow::Borrowed(""), 1));
    }
    let first = after_marker.chars().next()?;
    if first == '\t' {
        let tab_width = 4 - (column_after_marker % 4);
        let spaces_left = tab_width - 1;
        let expanded =
            expand_leading_tabs_with_col(&after_marker[1..], column_after_marker + tab_width);
        let mut s = String::with_capacity(spaces_left + expanded.len());
        for _ in 0..spaces_left {
            s.push(' ');
        }
        s.push_str(expanded.as_ref());
        return Some((std::borrow::Cow::Owned(s), 1));
    }
    if first == ' ' {
        let space_count = after_marker.bytes().take_while(|&b| b == b' ').count();
        if space_count == after_marker.len() {
            return Some((std::borrow::Cow::Borrowed(""), 1));
        }
        if space_count <= 4 {
            return Some((
                std::borrow::Cow::Borrowed(&after_marker[space_count..]),
                space_count,
            ));
        }
        return Some((std::borrow::Cow::Borrowed(&after_marker[1..]), 1));
    }
    None
}

fn list_marker_interrupts_paragraph(line: &str) -> bool {
    list_marker(line)
        .as_ref()
        .is_some_and(marker_interrupts_paragraph)
}

fn marker_interrupts_paragraph(marker: &Marker<'_>) -> bool {
    // CommonMark: a list interrupts a paragraph only when the first item has
    // content on the marker line, is indented <= 3 spaces, and (for ordered lists) starts at 1.
    if marker.indent > 3 || marker.rest.is_empty() {
        return false;
    }
    !marker.ordered || marker.start == 1
}

/// A list split into per-item bodies (marker/indent stripped, task marker
/// separated) without parsing them, plus the list flags and the number of lines
/// consumed. Body lines borrow from the source wherever possible: marker rests,
/// content-indent strips, and lazy continuations are all slices of the original
/// input, including blank lines whose residual whitespace may be literal code.
/// Shared by `parse_list_profiled_with_first_marker` (which parses each body) and
/// reference collection (which recurses into each body to find nested
/// definitions), so the two agree exactly on item boundaries.
struct ListSplit<'a> {
    ordered: bool,
    start: u64,
    tight: bool,
    /// `(task marker, body lines)` per item.
    items: Vec<(Option<bool>, Vec<std::borrow::Cow<'a, str>>)>,
    used: usize,
}

#[derive(Clone, Copy)]
enum TailContainer {
    Quote,
    List {
        content_indent: usize,
        ordered: bool,
        marker_char: char,
        // A blank immediately after an empty marker closes the item, even
        // when a later line reaches its former content indentation.
        empty: bool,
    },
}

#[derive(Default)]
enum TailLeaf {
    #[default]
    Boundary,
    Paragraph {
        table_columns: Option<usize>,
        table_has_pipe: bool,
    },
    Fence {
        ch: char,
        len: usize,
    },
    IndentedCode,
    Html(HtmlBlockEnd),
    Math,
    Table(TableBodyState),
    Footnote,
}

/// Track the current leaf block while a quote or list item is collected. Laziness is
/// permitted only for an open paragraph, including one inside nested lists or
/// quotes. Looking only at the previous line mistakes fenced/HTML/code content
/// for prose, while looking only at indentation rejects hanging paragraphs.
/// Each line visits at most the parser's bounded container depth; no accumulated
/// container body is reparsed to decide whether a lazy line belongs to it.
struct ContainerTail {
    profile: Profile,
    containers: Vec<TailContainer>,
    leaf: TailLeaf,
    // Follow the definition grammar incrementally, without retaining and
    // reparsing an ever-growing prefix of a long title. Definitions are removed
    // after collection; their remaining text can still continue lazily.
    reference_scan: Option<ReferenceDefinitionScan>,
}

impl ContainerTail {
    fn new(profile: Profile) -> Self {
        Self {
            profile,
            containers: Vec::new(),
            leaf: TailLeaf::Boundary,
            reference_scan: None,
        }
    }

    /// A blank belongs to a direct nested list only when the following line
    /// stays inside one of its items or begins a sibling of the same list.
    /// Merely having an open nested list is insufficient: a dedented paragraph
    /// or a differently marked list starts a new direct block of the parent.
    fn nested_list_owns_gap_before(&self, line: &str) -> bool {
        let Some(TailContainer::List {
            content_indent,
            ordered,
            marker_char,
            empty,
        }) = self.containers.first()
        else {
            return false;
        };
        (!*empty && leading_spaces(line) >= *content_indent)
            || list_marker(line).is_some_and(|marker| {
                marker.ordered == *ordered && marker.marker_char == *marker_char
            })
    }

    /// Blank runs between indented chunks belong to one code block, not to a
    /// pair of direct item blocks. A nested list handles its own code gaps when
    /// it is split; an unmarked blank closes a nested quote rather than keeping
    /// its code open. Only the item's current direct code block can claim this
    /// gap here.
    fn indented_code_owns_gap_before(&self, line: &str) -> bool {
        self.containers.is_empty()
            && matches!(self.leaf, TailLeaf::IndentedCode)
            && indented_code_start(line)
    }

    fn can_continue_lazily(&self, line: &str) -> bool {
        matches!(self.leaf, TailLeaf::Paragraph { .. })
            && !is_blank_line(line)
            // This line has already failed to match an enclosing container.
            // A list marker here begins a new block, including empty items and
            // ordered starts other than 1. The start-at-1 restriction applies
            // only to interruption of a paragraph in the same container.
            && list_marker(line).is_none()
            && !scanned_paragraph_interrupt(BlockStartScan::new(line, trim_space_tab(line)))
    }

    /// Keep an already-admitted lazy line in its paragraph when the collected
    /// container body is parsed. Four-column indentation prevents fences,
    /// headings, quotes and HTML from interrupting that paragraph; trimming it
    /// would change ownership. Escaping those markers instead would corrupt
    /// genuine inline code spans and inline HTML. Admitted setext-like lazy
    /// lines need the same protection even when originally unindented.
    fn lazy_line<'a>(&self, line: &'a str) -> std::borrow::Cow<'a, str> {
        let trimmed = trim_start_space_tab(line);
        let indent = leading_spaces(line);
        if indent < 4 {
            let promoted_marker = setext_underline(trimmed).is_some()
                || validated_table_delimiter_cell_count(trimmed).is_some()
                || (list_marker(trimmed).is_some() && list_marker(line).is_none());
            if !promoted_marker {
                return std::borrow::Cow::Borrowed(trimmed);
            }
        }
        // Nested lists will strip their content columns again. Leave four
        // columns at the paragraph after all those strips. Container depth is
        // capped, and each list's content indent is at most 17 columns, so the
        // extra prefix is bounded independently of the document's line count.
        let minimum = 4 + self
            .containers
            .iter()
            .map(|container| match container {
                TailContainer::List { content_indent, .. } => *content_indent,
                TailContainer::Quote => 0,
            })
            .sum::<usize>();
        if indent >= minimum {
            return std::borrow::Cow::Borrowed(line);
        }
        let mut padded = String::with_capacity(minimum - indent + line.len());
        padded.extend(std::iter::repeat_n(' ', minimum - indent));
        padded.push_str(line);
        std::borrow::Cow::Owned(padded)
    }

    fn retains_literal_blank(&self) -> bool {
        matches!(
            self.leaf,
            TailLeaf::Fence { .. } | TailLeaf::Html(HtmlBlockEnd::Marker(_)) | TailLeaf::Math
        ) && !self
            .containers
            .iter()
            .any(|container| matches!(container, TailContainer::Quote))
    }

    fn observe(&mut self, line: &str, padding: &LazyLinePadding) {
        // An outer quote may have added padding that lets this line reach a
        // nested item's content column. It is still a paragraph continuation,
        // never the second line of a table.
        if let TailLeaf::Paragraph { table_columns, .. } = &mut self.leaf
            && table_columns.is_some()
            && padding.contains(line.as_ptr() as usize)
        {
            *table_columns = None;
        }
        self.observe_at(line, 0);
    }

    fn observe_at(&mut self, line: &str, depth: usize) {
        if let Some(container) = self.containers.get(depth).copied() {
            let sibling = match container {
                TailContainer::Quote => {
                    if blockquote_marker_start(line) {
                        self.observe_at(strip_blockquote_marker(line).as_ref(), depth + 1);
                        return;
                    }
                    false
                }
                TailContainer::List {
                    content_indent,
                    empty,
                    ..
                } => {
                    if is_blank_line(line) && !empty {
                        self.observe_at(strip_n(line, content_indent), depth + 1);
                        return;
                    }
                    if !is_blank_line(line) && leading_spaces(line) >= content_indent {
                        if let TailContainer::List { empty, .. } = &mut self.containers[depth] {
                            *empty = false;
                        }
                        self.observe_at(strip_n(line, content_indent), depth + 1);
                        return;
                    }
                    list_marker(line).is_some()
                }
            };
            if !sibling && self.can_continue_lazily(line) {
                // The first paragraph line can no longer become a header on
                // a later explicitly marked line.
                if let TailLeaf::Paragraph { table_columns, .. } = &mut self.leaf {
                    *table_columns = None;
                }
                return;
            }
            self.containers.truncate(depth);
            self.leaf = TailLeaf::Boundary;
            self.reference_scan = None;
        }

        if let Some(scan) = &mut self.reference_scan {
            match scan.line(line) {
                Some(ReferenceProgress::Pending) => {}
                Some(progress) => {
                    self.leaf = TailLeaf::Paragraph {
                        table_columns: None,
                        table_has_pipe: false,
                    };
                    if progress == ReferenceProgress::Title {
                        self.reference_scan = None;
                    }
                    return;
                }
                None => self.reference_scan = None,
            }
        }

        match self.leaf {
            TailLeaf::Fence { ch, len } => {
                if is_close_fence(line, ch, len) {
                    self.leaf = TailLeaf::Boundary;
                }
                return;
            }
            TailLeaf::Html(end) => {
                let closed = match end {
                    HtmlBlockEnd::Marker(markers) => markers
                        .iter()
                        .any(|marker| contains_ascii_ignore_case(line, marker)),
                    HtmlBlockEnd::Blank | HtmlBlockEnd::BlankNonInterrupting => is_blank_line(line),
                };
                if closed {
                    self.leaf = TailLeaf::Boundary;
                }
                return;
            }
            TailLeaf::Math => {
                if math_block_close(line).is_some() {
                    self.leaf = TailLeaf::Boundary;
                }
                return;
            }
            TailLeaf::IndentedCode | TailLeaf::Footnote
                if is_blank_line(line) || leading_spaces(line) >= 4 =>
            {
                return;
            }
            TailLeaf::Table(mut body) if is_table_row_source(line) => {
                self.leaf = if body.admit_columns(split_table_row_cell_count(self.profile, line)) {
                    TailLeaf::Table(body)
                } else {
                    // Match the parser's lossless padding fallback, including
                    // its refusal to promote this row into a definition/header.
                    TailLeaf::Paragraph {
                        table_columns: None,
                        table_has_pipe: false,
                    }
                };
                return;
            }
            TailLeaf::Paragraph {
                table_columns,
                table_has_pipe,
            } if !is_blank_line(line) => {
                if let Some(columns) = table_columns
                    && (table_has_pipe || line.contains('|'))
                    && Some(columns) == validated_table_delimiter_cell_count(line)
                {
                    self.leaf = TailLeaf::Table(TableBodyState::new(columns));
                    return;
                }
                if setext_underline(line).is_some() {
                    self.leaf = TailLeaf::Boundary;
                    return;
                }
                if !scanned_paragraph_interrupt(BlockStartScan::new(line, trim_space_tab(line))) {
                    self.leaf = TailLeaf::Paragraph {
                        table_columns: None,
                        table_has_pipe: false,
                    };
                    return;
                }
            }
            _ => {}
        }
        self.leaf = TailLeaf::Boundary;
        if is_blank_line(line) || is_thematic_break(line) || atx_heading(line).is_some() {
            return;
        }
        if let Some((ch, len, _)) = open_fence(line) {
            self.leaf = TailLeaf::Fence { ch, len };
        } else if let Some(start) = math_block_start(line) {
            if matches!(start, MathBlockStart::Multiline(_)) {
                self.leaf = TailLeaf::Math;
            }
        } else if indented_code_start(line) {
            self.leaf = TailLeaf::IndentedCode;
        } else if footnote_definition_marker(line) {
            self.leaf = TailLeaf::Footnote;
        } else if blockquote_marker_start(line) {
            if depth < MAX_BLOCK_NESTING_DEPTH {
                self.reference_scan = None;
                self.containers.push(TailContainer::Quote);
                self.observe_at(strip_blockquote_marker(line).as_ref(), depth + 1);
            }
        } else if let Some(end) = html_block_kind(line) {
            self.leaf = TailLeaf::Html(end);
            // A comment or raw-text element may close on its opening line.
            if matches!(end, HtmlBlockEnd::Marker(_)) {
                self.observe_at(line, depth);
            }
        } else if let Some(marker) = list_marker(line) {
            if depth < MAX_BLOCK_NESTING_DEPTH {
                self.reference_scan = None;
                self.containers.push(TailContainer::List {
                    content_indent: marker.content_indent,
                    ordered: marker.ordered,
                    marker_char: marker.marker_char,
                    empty: is_blank_line(marker.rest.as_ref()),
                });
                self.observe_at(split_task_marker(marker.rest.as_ref()).1, depth + 1);
            }
        } else {
            if self.reference_scan.is_none() && trim_start_space_tab(line).starts_with('[') {
                let mut scan = ReferenceDefinitionScan::new();
                if let Some(progress) = scan.line(line) {
                    if progress != ReferenceProgress::Title {
                        self.reference_scan = Some(scan);
                    }
                    self.leaf = TailLeaf::Paragraph {
                        table_columns: None,
                        table_has_pipe: false,
                    };
                    return;
                }
            }
            self.leaf = TailLeaf::Paragraph {
                table_columns: is_table_row_source(line)
                    .then(|| split_table_row_cell_count(self.profile, line)),
                table_has_pipe: line.contains('|'),
            };
        }
    }
}

fn split_list_items_with_first_marker_tracked<'a>(
    profile: Profile,
    lines: &[&'a str],
    first: Marker<'a>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
    padding: &mut LazyLinePadding,
    mut tabs: Option<&mut LiteralTabs>,
) -> ListSplit<'a> {
    let ordered = first.ordered;
    let start = first.start;
    let mut items: Vec<(Option<bool>, Vec<std::borrow::Cow<'a, str>>)> = Vec::new();
    let mut tight = true;
    let mut i = 0;
    while i < lines.len() {
        let marker = if i == 0 {
            Some(first.clone())
        } else {
            list_marker(lines[i])
        };
        let Some(m) = marker.filter(|m| m.ordered == ordered && m.marker_char == first.marker_char)
        else {
            break;
        };
        let item_origin = lines[i];
        let mut item_lines: Vec<std::borrow::Cow<'a, str>> = vec![m.rest.clone()];
        let mut tail = ContainerTail::new(profile);
        tail.observe(split_task_marker(m.rest.as_ref()).1, padding);
        i += 1;

        while i < lines.len() {
            if is_blank_line(lines[i]) && tail.retains_literal_blank() {
                let stripped = if leading_spaces(lines[i]) >= m.content_indent {
                    strip_n(lines[i], m.content_indent)
                } else {
                    ""
                };
                tail.observe(stripped, padding);
                item_lines.push(std::borrow::Cow::Borrowed(stripped));
                i += 1;
                continue;
            }

            if is_blank_line(lines[i]) {
                let mut j = i + 1;
                while j < lines.len() && is_blank_line(lines[j]) {
                    j += 1;
                }
                let empty_item = item_lines.len() == 1 && is_blank_line(m.rest.as_ref());
                if j < lines.len()
                    && list_marker(lines[j]).is_some_and(|next| {
                        next.ordered == ordered
                            && next.marker_char == first.marker_char
                            && (empty_item || next.indent < m.content_indent)
                    })
                {
                    tight = false;
                    i = j;
                    break;
                }
                // The marker line already used the one allowed initial blank.
                // A further blank closes an empty item at any position in a
                // list. Its old indentation must not capture later blocks or
                // harvest reference definitions from outside indented code.
                // A same-type sibling above can still continue this list.
                if empty_item {
                    break;
                }
                // A blank followed by another direct block makes this list
                // loose. Extra indentation alone does not imply a nested list:
                // one to three extra columns still allow paragraphs, fences,
                // or quotes, and four or more can start indented code.
                // A live direct nested list owns its deeper blank separators.
                // Earlier literal list markers or already-closed lists do not,
                // and a list inside a quote cannot own a gap outside that quote.
                if j < lines.len() {
                    let next_indent = leading_spaces(lines[j]);
                    if next_indent >= m.content_indent
                        && !tail.nested_list_owns_gap_before(strip_n(lines[j], m.content_indent))
                        && !tail.indented_code_owns_gap_before(strip_n(lines[j], m.content_indent))
                    {
                        tight = false;
                    }
                }
                // Classify this gap once: observing its first blank can close
                // an empty nested item. Reclassifying the remaining blanks
                // would incorrectly assign a following sibling to the parent.
                // Borrow every stripped row so indented code retains both its
                // blank lines and their literal spaces/tabs. Replacing them
                // with empty strings loses source provenance before the code
                // parser can remove its four structural columns.
                tail.observe("", padding);
                item_lines.extend(
                    lines[i..j]
                        .iter()
                        .map(|line| std::borrow::Cow::Borrowed(strip_n(line, m.content_indent))),
                );
                i = j;
                continue;
            }

            if let Some(next) = list_marker(lines[i]) {
                // A marker not indented enough for this item's content is a
                // sibling, irrespective of its type, number, or empty body.
                // Only sufficiently indented markers can be paragraph text
                // inside the item (CommonMark 5.3, examples 310-313).
                if next.indent < m.content_indent {
                    break;
                }
            }

            if is_thematic_break(lines[i]) && leading_spaces(lines[i]) <= m.indent {
                break;
            }

            if leading_spaces(lines[i]) >= m.content_indent {
                let stripped = strip_n(lines[i], m.content_indent);
                // Preserve the source's real paragraph boundaries. A non-1
                // ordered marker cannot interrupt prose, even inside an item;
                // a subsequent item in an existing nested list also must not
                // acquire a blank merely because the prior item spans lines.
                tail.observe(stripped, padding);
                item_lines.push(std::borrow::Cow::Borrowed(stripped));
            } else if item_lines
                .last()
                .is_some_and(|prev| is_blank_line(prev.as_ref()))
            {
                // A blank line separates this unindented line from the item, so
                // there is no open paragraph to lazily continue: it begins a new
                // top-level block and ends the list. (CommonMark lazy continuation
                // only extends an *open* paragraph — never after a blank line.)
                break;
            } else {
                // CommonMark lazy continuation: an unindented, non-marker line
                // continues only an OPEN paragraph, never a code/HTML block or
                // completed heading, and cannot start a new block outside it.
                if !tail.can_continue_lazily(lines[i]) {
                    break;
                }
                let lazy = tail.lazy_line(lines[i]);
                padding.record(lazy.as_ref());
                if let std::borrow::Cow::Owned(copied) = &lazy
                    && let Some(tracker) = &mut tracker
                {
                    tracker.map_suffix(copied, lines[i]);
                }
                if let std::borrow::Cow::Owned(copied) = &lazy
                    && let Some(tabs) = &mut tabs
                {
                    tabs.copied_suffix(copied, lines[i]);
                }
                tail.observe(lazy.as_ref(), padding);
                item_lines.push(lazy);
            }
            i += 1;
        }

        let (task, first_body) = split_task_marker(item_lines[0].as_ref());
        item_lines[0] = std::borrow::Cow::Owned(first_body.to_string());
        if let Some(tabs) = &mut tabs {
            tabs.marker_body(item_lines[0].as_ref(), item_origin, &m);
        }
        if let Some(tracker) = &mut tracker {
            tracker.map_suffix(item_lines[0].as_ref(), item_origin);
        }
        items.push((task, item_lines));
    }
    ListSplit {
        ordered,
        start,
        tight,
        items,
        used: i,
    }
}

#[inline(never)]
fn parse_list_profiled_with_first_marker(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    first: Marker<'_>,
) -> (List, usize) {
    let checkpoint = profiler.destination_checkpoint();
    let tab_checkpoint = profiler.literal_tabs.checkpoint();
    let split = split_list_items_with_first_marker_tracked(
        profiler.profile,
        lines,
        first,
        profiler.destinations.as_mut(),
        &mut profiler.lazy_line_padding,
        Some(&mut profiler.literal_tabs),
    );
    let parsed = parse_list_split(split, refs, profiler);
    profiler.literal_tabs.restore_checkpoint(tab_checkpoint);
    profiler.destination_restore(checkpoint);
    parsed
}

fn parse_list_split(
    split: ListSplit<'_>,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> (List, usize) {
    let mut items = Vec::with_capacity(split.items.len());
    // Source maps and padding provenance share the enclosing list's lifetime.
    // Retain every item buffer until all items have been parsed.
    for (task, body) in &split.items {
        let str_refs: Vec<&str> = body.iter().map(|s| s.as_ref()).collect();
        items.push(ListItem {
            task: *task,
            blocks: parse_blocks_bounded(&str_refs, refs, profiler),
        });
    }
    (
        List {
            ordered: split.ordered,
            start: split.start,
            tight: split.tight,
            items,
        },
        split.used,
    )
}

fn split_task_marker(text: &str) -> (Option<bool>, &str) {
    // A checkbox-shaped token inside the item's first indented code block is
    // literal code. Stripping it here would turn that block into live prose
    // (or even a reference definition) before either parser sees it.
    // Do not remeasure an unexpanded tab from column zero: its width depends
    // on the enclosing marker's original column. Admit only indentation that
    // reaches four columns at every possible tab phase. This includes mixed
    // spaces/tabs without changing ambiguous container-padding behavior.
    if has_unambiguous_code_indent(text) {
        return (None, text);
    }
    let trimmed = trim_start_space_tab(text);
    // GFM requires the checkbox to be followed by at least one whitespace
    // character (or to be the item's entire content). Without this, `[x]foo`
    // renders as a checkbox plus "foo", and — worse — a list item whose text is a
    // reference definition like `[x]: /url` is mangled into a checkbox with body
    // ": /url", silently losing the definition.
    let (checked, after) = if let Some(rest) = trimmed.strip_prefix("[ ]") {
        (false, rest)
    } else if let Some(rest) = trimmed
        .strip_prefix("[x]")
        .or_else(|| trimmed.strip_prefix("[X]"))
    {
        (true, rest)
    } else {
        return (None, text);
    };
    match after.chars().next() {
        // A bare checkbox that is the entire item (e.g. `- [x]`).
        None => (Some(checked), after),
        // Consume exactly one whitespace separator, as the old prefixes did.
        Some(c) if c == ' ' || c == '\t' => (Some(checked), &after[c.len_utf8()..]),
        // Any other following character means this was never a checkbox.
        _ => (None, text),
    }
}

/// Container stripping does not retain the original physical tab column.
/// Four-column indentation is nevertheless certain when every tab phase
/// reaches it. Each phase examines at most four whitespace bytes, so even
/// very long indentation needs only bounded work and no allocation here.
fn has_unambiguous_code_indent(text: &str) -> bool {
    (0..4).all(|start| {
        let mut column = start;
        for byte in text.bytes() {
            match byte {
                b' ' => column += 1,
                b'\t' => column += 4 - column % 4,
                _ => return false,
            }
            if column - start >= 4 {
                return true;
            }
        }
        false
    })
}

// ---- tables -----------------------------------------------------------------

fn is_table_padding(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\u{000b}' | '\u{000c}')
}

/// Delimiter padding is ASCII syntax. Unicode spacing belongs to the authored
/// cell: accepting it around hyphens can invent a table from prose and discard
/// the extra cells of following lines.
fn trim_table_padding(text: &str) -> &str {
    text.trim_matches(is_table_padding)
}

fn trim_table_cell(text: &str, after_pipe: bool) -> &str {
    // GFM consumes ASCII table padding immediately after a separator. Within
    // the cell itself only ordinary spaces/tabs are padding, so trailing
    // vertical tabs/form feeds and every Unicode space remain content.
    let text = if after_pipe {
        text.trim_start_matches(is_table_padding)
    } else {
        trim_start_space_tab(text)
    };
    trim_end_space_tab(text)
}

fn scan_table_delimiter<F>(line: &str, mut push_align: F) -> Option<usize>
where
    F: FnMut(Align),
{
    let t = trim_space_tab(line);
    if !t.as_bytes().contains(&b'-') {
        return None;
    }
    let mut count = 0usize;
    for cell in table_delimiter_row_inner_from_trimmed(t).split('|') {
        let cell = trim_table_padding(cell);
        // Financial tables opt in explicitly: a terminal dot after at least
        // three hyphens requests a measured decimal anchor. Colon alignment
        // and ordinary GFM delimiters retain their existing interpretation.
        if let Some(core) = cell.strip_suffix('.')
            && core.len() >= 3
            && core.bytes().all(|byte| byte == b'-')
        {
            push_align(Align::Decimal);
            count += 1;
            continue;
        }
        // Every delimiter cell needs at least one hyphen and no more than
        // one alignment colon at either edge. Accepting empty cells or
        // repeated colons invents a table from ordinary paragraph text; its
        // row truncation can discard content and expose false references.
        let core = cell.strip_prefix(':').unwrap_or(cell);
        let core = core.strip_suffix(':').unwrap_or(core);
        if core.is_empty() || !core.as_bytes().iter().all(|byte| *byte == b'-') {
            return None;
        }
        let left = cell.starts_with(':');
        let right = cell.ends_with(':');
        push_align(match (left, right) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::None,
        });
        count += 1;
    }
    Some(count)
}

fn validated_table_delimiter_cell_count(line: &str) -> Option<usize> {
    scan_table_delimiter(line, |_| {})
}

fn validated_table_delimiter_alignments(line: &str) -> Option<Vec<Align>> {
    let mut align = Vec::new();
    scan_table_delimiter(line, |cell_align| align.push(cell_align))?;
    Some(align)
}

#[cfg(test)]
fn split_table_row(line: &str) -> Vec<&str> {
    let mut cells = Vec::new();
    split_table_row_into(Profile::GfmPlus, line, &mut cells);
    cells
}

fn split_table_row_cell_count(profile: Profile, line: &str) -> usize {
    let mut count = 0;
    visit_table_row_cells(profile, line, |_| count += 1);
    count
}

fn split_table_row_into<'a>(profile: Profile, line: &'a str, cells: &mut Vec<&'a str>) {
    cells.clear();
    visit_table_row_cells(profile, line, |cell| cells.push(cell));
}

fn visit_table_row_cells<'a>(profile: Profile, line: &'a str, mut emit: impl FnMut(&'a str)) {
    let t = trim_space_tab(line);
    let leading_pipe = t.starts_with('|');
    let t = t.strip_prefix('|').unwrap_or(t);
    // GFM splits cells before parsing their inline content, even inside code
    // spans or formulas. GFM-Plus also supports protected, unescaped pipes.
    let needs_scanner = t
        .as_bytes()
        .iter()
        .any(|byte| *byte == b'\\' || (profile == Profile::GfmPlus && matches!(byte, b'`' | b'$')));
    if !needs_scanner {
        let without_padding = t.trim_end_matches(is_table_padding);
        let cells = without_padding.strip_suffix('|').unwrap_or(t);
        for (index, cell) in cells.split('|').enumerate() {
            emit(trim_table_cell(cell, leading_pipe || index > 0));
        }
        return;
    }
    // Preserve the established extension that protects unescaped pipes inside
    // matched code spans. An unmatched opener is literal and cannot hide later
    // cell separators. Index maximal backtick runs once, so adversarial rows
    // with many unmatched lengths cannot repeatedly rescan the remaining row.
    let bytes = t.as_bytes();
    let mut code_runs: HashMap<usize, Vec<usize>> = HashMap::new();
    if profile == Profile::GfmPlus {
        let mut pos = 0;
        while pos < bytes.len() {
            if bytes[pos] == b'`' {
                let len = ascii_run_len(bytes, pos, b'`');
                code_runs.entry(len).or_default().push(pos);
                pos += len;
            } else {
                pos += 1;
            }
        }
    }
    // Math uses the same delimiter admission rules as the inline parser. Its
    // closing runs are indexed once: many unmatched dollars must not repeatedly
    // rescan the row, or prevent a later formula from protecting its own pipes.
    let math_runs = (profile == Profile::GfmPlus).then(|| MathDelimiterIndex::new(bytes));
    let mut cell_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            // Escapes apply outside code. Inside code the next same-length
            // run closes even when immediately preceded by a backslash.
            i += usize::from(i + 1 < bytes.len()) + 1;
        } else if profile == Profile::GfmPlus && bytes[i] == b'`' {
            let len = ascii_run_len(bytes, i, b'`');
            let close = code_runs
                .get(&len)
                .and_then(|runs| runs.get(runs.partition_point(|&start| start < i + len)));
            if let Some(&end) = close {
                i = end + len;
            } else {
                i += len;
            }
        } else if bytes[i] == b'$'
            && let Some(math_runs) = &math_runs
        {
            let len = ascii_run_len(bytes, i, b'$');
            if len > 2 {
                // The inline tokenizer treats the leading dollars of a longer
                // run as literal, then tries its final double/single suffix.
                // Skip that literal prefix together to keep this scan linear.
                i += len - 2;
                continue;
            }
            if let Some(after) = math_delimiter_content_start(bytes, i, len, len)
                && let Some(end) = math_runs.close_after(bytes, after, len, true)
            {
                i = end + len;
            } else {
                i += 1;
            }
        } else if bytes[i] == b'|' {
            emit(trim_table_cell(
                &t[cell_start..i],
                leading_pipe || cell_start > 0,
            ));
            cell_start = i + 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    // Only an actual final separator is optional. A final escaped pipe belongs
    // to the cell and must not be stripped before the scanner sees its escape.
    if cell_start < t.len() || t.is_empty() {
        let tail = &t[cell_start..];
        if cell_start == 0 || !trim_table_padding(tail).is_empty() {
            emit(trim_table_cell(tail, leading_pipe || cell_start > 0));
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn table_delimiter_row_inner(line: &str) -> &str {
    table_delimiter_row_inner_from_trimmed(trim_space_tab(line))
}

fn table_delimiter_row_inner_from_trimmed(t: &str) -> &str {
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.trim_end_matches(is_table_padding);
    t.strip_suffix('|').unwrap_or(t)
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn table_delimiter_cell_count(line: &str) -> usize {
    table_delimiter_row_inner(line).split('|').count()
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
fn split_table_delimiter_alignments(line: &str) -> Vec<Align> {
    table_delimiter_row_inner(line)
        .split('|')
        .map(|cell| {
            let cell = cell.trim();
            if cell.ends_with('.') {
                return Align::Decimal;
            }
            let left = cell.starts_with(':');
            let right = cell.ends_with(':');
            match (left, right) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                (false, false) => Align::None,
            }
        })
        .collect()
}

fn ascii_run_len(bytes: &[u8], i: usize, byte: u8) -> usize {
    bytes[i..]
        .iter()
        .take_while(|&&candidate| candidate == byte)
        .count()
}

fn parse_table_profiled(
    lines: &[&str],
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    align: Vec<Align>,
) -> Option<(Table, TableExtent)> {
    let mut header = Vec::new();
    split_table_row_into(profiler.profile, lines[0], &mut header);
    let cols = header.len();
    if cols == 0 || align.len() != cols {
        return None;
    }
    let head: Vec<Vec<Inline>> = header
        .iter()
        .map(|c| parse_table_cell_profiled(c, refs, profiler))
        .collect();
    let mut rows = Vec::new();
    let mut row_cells = Vec::with_capacity(cols);
    let mut body = TableBodyState::new(cols);
    let mut i = 2;
    let mut padding_exhausted = false;
    while i < lines.len() && is_table_row_source(lines[i]) {
        split_table_row_into(profiler.profile, lines[i], &mut row_cells);
        if !body.admit_columns(row_cells.len()) {
            padding_exhausted = true;
            break;
        }
        let mut cells: Vec<Vec<Inline>> = row_cells
            .iter()
            .take(cols)
            .map(|c| parse_table_cell_profiled(c, refs, profiler))
            .collect();
        cells.resize_with(cols, Vec::new);
        rows.push(cells);
        i += 1;
    }
    Some((
        Table {
            align,
            head,
            rows,
            col_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        TableExtent {
            lines: i,
            padding_exhausted,
        },
    ))
}

fn parse_table_cell_profiled(
    text: &str,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Inline> {
    let previous = profiler.table_cell_code_escapes;
    profiler.table_cell_code_escapes = text.contains("\\|");
    let parsed = parse_inlines_with_refs_profiled(text, refs, profiler);
    profiler.table_cell_code_escapes = previous;
    parsed
}

// ---- inline parser ----------------------------------------------------------

/// Parse a run of text (which may contain `\n`) into inline elements.
#[must_use]
pub fn parse_inlines(text: &str) -> Vec<Inline> {
    let source = normalized::NormalizedSource::new(text);
    parse_inlines_with_refs(source.as_str(), &ReferenceMap::new())
}

fn parse_inlines_with_refs(text: &str, refs: &ReferenceMap) -> Vec<Inline> {
    let mut profiler = ParseProfiler::disabled();
    parse_inlines_with_refs_profiled(text, refs, &mut profiler)
}

fn parse_inlines_with_refs_profiled(
    text: &str,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
) -> Vec<Inline> {
    let started = profiler.checkpoint();
    let maybe_cacheable = profiler
        .destinations
        .as_ref()
        .is_none_or(|tracker| tracker.diagnostics_only())
        && profiler.inline_parse_depth == 0
        && !profiler.table_cell_code_escapes
        && inline_cache_size_allows(text);
    let needs_full_parse = maybe_cacheable.then(|| inline_text_needs_full_parse(text));
    let cacheable = maybe_cacheable && needs_full_parse == Some(true);
    if cacheable && let Some((inlines, limit)) = profiler.inline_cache.get(text) {
        profiler.inline_limit_diagnostic(&[text], limit);
        let char_count = if profiler.enabled {
            text.chars().count()
        } else {
            0
        };
        let allocations = if profiler.enabled {
            inline_tree_node_count(&inlines)
        } else {
            0
        };
        profiler.record_since(
            "inline_parse",
            char_count,
            text.len(),
            allocations,
            INLINE_PARSE_NOTES,
            started,
        );
        return inlines;
    }

    profiler.inline_work.limit = None;
    profiler.inline_parse_depth += 1;
    let inlines =
        parse_inlines_with_refs_profiled_uncached(text, refs, profiler, started, needs_full_parse);
    profiler.inline_parse_depth -= 1;

    let limit = profiler.inline_work.limit;
    profiler.inline_limit_diagnostic(&[text], limit);

    if cacheable && profiler.inline_cache.admit(text) {
        profiler.inline_cache.insert(text, &inlines, limit);
    }

    inlines
}

fn parse_inlines_with_refs_profiled_uncached(
    text: &str,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    started: Option<ParseStageStart>,
    needs_full_parse: Option<bool>,
) -> Vec<Inline> {
    if !needs_full_parse.unwrap_or_else(|| inline_text_needs_full_parse(text)) {
        return record_plain_inline_parse(text, profiler, started);
    }
    let bytes = collect_inline_chars_from_text(text);
    if let Some(tracker) = &mut profiler.destinations {
        tracker.push_chars_text(&bytes, text);
    }
    let parsed = parse_inlines_chars_with_refs_profiled(
        &bytes,
        text.len(),
        refs,
        InlineContext::Prose,
        profiler,
        started,
    );
    if let Some(tracker) = &mut profiler.destinations {
        tracker.pop_chars();
    }
    parsed
}

fn record_plain_inline_parse(
    text: &str,
    profiler: &mut ParseProfiler,
    started: Option<ParseStageStart>,
) -> Vec<Inline> {
    if let Some(tracker) = &mut profiler.destinations {
        tracker.reading_plain_text(text);
    }
    let inlines = if text.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(text.to_string())]
    };
    let char_count = if profiler.enabled {
        text.chars().count()
    } else {
        0
    };
    profiler.record_since(
        "inline_parse",
        char_count,
        text.len(),
        inlines.len(),
        INLINE_PARSE_NOTES,
        started,
    );
    inlines
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineContext {
    Prose,
    /// An explicit link or image already owns this label. GFM's bare URL/email
    /// extension must leave its text alone; explicit nested links and angle
    /// autolinks still participate in CommonMark's inner-link precedence.
    LinkLabel,
}

/// Nested-inline entry for spans that already exist as a slice of the parent
/// run's char buffer (link text and reference-link text).
/// Behaves exactly like `parse_inlines_with_refs_profiled` at depth > 0 — no
/// cache consult or insert (admission is depth-0 only) — while skipping the
/// collect-to-String + re-decode round-trip through
/// `collect_inline_chars_from_text`.
fn parse_inlines_chars_nested(
    chars: &[char],
    refs: &ReferenceMap,
    context: InlineContext,
    profiler: &mut ParseProfiler,
) -> Vec<Inline> {
    if !profiler.inline_work.exhausted && profiler.inline_work.depth >= MAX_INLINE_PARSE_RECURSION {
        profiler.inline_work.exhaust(InlineLimit::Depth);
    }
    if profiler.inline_work.exhausted || !profiler.inline_work.charge(chars.len()) {
        // Abandon speculative work without collecting another potentially large
        // label. The outermost run preserves the complete source as literal text
        // and rolls back any destination spans from its discarded parse.
        return Vec::new();
    }
    let started = profiler.checkpoint();
    profiler.inline_parse_depth += 1;
    let inlines = if !inline_chars_needs_full_parse(chars) {
        record_plain_inline_chars_parse(chars, profiler, started)
    } else {
        let byte_len = inline_chars_byte_len(chars, profiler.enabled);
        parse_inlines_chars_with_refs_profiled(chars, byte_len, refs, context, profiler, started)
    };
    profiler.inline_parse_depth -= 1;
    inlines
}

fn record_plain_inline_chars_parse(
    chars: &[char],
    profiler: &mut ParseProfiler,
    started: Option<ParseStageStart>,
) -> Vec<Inline> {
    if let Some(tracker) = &mut profiler.destinations {
        tracker.reading_literal(chars, 0..chars.len(), true);
    }
    let inlines = if chars.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(chars.iter().collect())]
    };
    let char_count = if profiler.enabled { chars.len() } else { 0 };
    profiler.record_since(
        "inline_parse",
        char_count,
        inline_chars_byte_len(chars, profiler.enabled),
        inlines.len(),
        INLINE_PARSE_NOTES,
        started,
    );
    inlines
}

/// Byte length of a char slice — the `str::len` of the equivalent text —
/// computed only when the profiler needs it for its stage ledger.
fn inline_chars_byte_len(chars: &[char], enabled: bool) -> usize {
    if enabled {
        chars.iter().map(|c| c.len_utf8()).sum()
    } else {
        0
    }
}

/// Parse a GFM footnote-reference id starting at `start` (just past `[^`).
/// Returns (id, index-past-the-closing-`]`) when the id is a GFM-legal id
/// (non-empty, no whitespace/`[`/`]`, no ASCII controls, ≤128 bytes).
fn parse_footnote_ref_id(bytes: &[char], start: usize) -> Option<(String, usize)> {
    let mut id = String::new();
    let mut i = start;
    while i < bytes.len() {
        let c = bytes[i];
        if c == ']' {
            if !is_safe_footnote_id(&id) {
                return None;
            }
            return Some((id, i + 1));
        }
        if !is_safe_footnote_id_char(c) {
            return None;
        }
        if id.len() >= 128 {
            return None;
        }
        id.push(c);
        i += 1;
    }
    None
}

fn inline_text_needs_full_parse(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' | b'\n' | b'\r' | b'`' | b'!' | b'[' | b'<' | b'&' | b'~' | b'*' | b'_'
            | b'@' | b'$' => return true,
            b':' if bytes[i..].starts_with(b"://") && inline_http_scheme_before_colon(bytes, i) => {
                return true;
            }
            b'.' if inline_www_prefix_before_dot(bytes, i) => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn inline_http_scheme_before_colon(bytes: &[u8], colon: usize) -> bool {
    (colon >= 4
        && bytes
            .get(colon - 4..colon)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case(b"http")))
        || (colon >= 5
            && bytes
                .get(colon - 5..colon)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case(b"https")))
}

fn inline_www_prefix_before_dot(bytes: &[u8], dot: usize) -> bool {
    dot >= 3
        && bytes
            .get(dot - 3..dot)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"www"))
}

/// Char-slice mirror of `inline_text_needs_full_parse` so nested inline spans
/// can be gated without materializing a String. Equivalent by construction:
/// every special byte is ASCII (UTF-8 never embeds ASCII bytes inside multibyte
/// sequences, so byte equality and char equality agree), and the `://`/`www`
/// checks are pure ASCII window comparisons at the same positions.
fn inline_chars_needs_full_parse(chars: &[char]) -> bool {
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if matches!(
            c,
            '\\' | '\n' | '\r' | '`' | '!' | '[' | '<' | '&' | '~' | '*' | '_' | '@' | '$'
        ) {
            return true;
        }
        if c == ':'
            && chars.get(i + 1) == Some(&'/')
            && chars.get(i + 2) == Some(&'/')
            && inline_chars_http_scheme_before_colon(chars, i)
        {
            return true;
        }
        if c == '.' && inline_chars_www_prefix_before_dot(chars, i) {
            return true;
        }
        i += 1;
    }
    false
}

fn inline_chars_http_scheme_before_colon(chars: &[char], colon: usize) -> bool {
    (colon >= 4 && starts_with_ascii_chars_ignore_case(chars, colon - 4, b"http"))
        || (colon >= 5 && starts_with_ascii_chars_ignore_case(chars, colon - 5, b"https"))
}

fn inline_chars_www_prefix_before_dot(chars: &[char], dot: usize) -> bool {
    dot >= 3 && starts_with_ascii_chars_ignore_case(chars, dot - 3, b"www")
}

fn parse_inlines_chars_with_refs_profiled(
    bytes: &[char],
    byte_len: usize,
    refs: &ReferenceMap,
    context: InlineContext,
    profiler: &mut ParseProfiler,
    started: Option<ParseStageStart>,
) -> Vec<Inline> {
    let outermost = profiler.inline_work.depth == 0;
    if outermost {
        profiler.inline_work.remaining = bytes
            .len()
            .saturating_mul(INLINE_PARSE_WORK_MULTIPLIER)
            .max(4096);
        profiler.inline_work.exhausted = false;
        profiler.inline_work.limit = None;
    }
    let destination_mark = profiler.destination_mark();
    profiler.inline_work.depth += 1;
    // Inline parsing is two phases. Phase 1 (this loop) tokenizes the text into a
    // flat list of `InlineEl` nodes: finalized inlines (code, links, images,
    // autolinks, raw HTML, breaks) interleaved with raw `*`/`_`/`~~`
    // delimiter runs. Phase 2 (`resolve_emphasis`) runs the CommonMark
    // "process emphasis" delimiter-stack algorithm over that list to pair openers
    // with closers and build the correct nested `Emphasis`/`Strong` tree.
    let mut els: Vec<InlineEl> = Vec::new();
    // A link label has fixed tokenization rules, so its candidates can share a
    // compact bracket table. Prose must instead probe only an actual tokenizer
    // candidate: a `[` inside an already consumed GFM bare URL is not an opener.
    let mut bracket_pairs: Option<BracketPairs> = None;
    let mut unmatched_brackets = Vec::new();
    let mut code_runs = CodeSpanSearch::default();
    let maybe_bare_email = context == InlineContext::Prose && bytes.contains(&'@');
    let mut buf = String::new();
    let mut i = 0;
    let mut has_emphasis_delimiters = false;
    let flush = |buf: &mut String, els: &mut Vec<InlineEl>| {
        if !buf.is_empty() {
            els.push(InlineEl::Text(std::mem::take(buf)));
        }
    };
    while i < bytes.len() {
        if profiler.inline_work.exhausted {
            break;
        }
        let c = bytes[i];
        match c {
            '\\' if i + 1 < bytes.len() && is_ascii_punct(bytes[i + 1]) => {
                if let Some(tracker) = &mut profiler.destinations {
                    tracker.reading_escape(bytes, i);
                }
                if profiler.protect_punctuation
                    && crate::smart_punctuation::is_smart_mark(bytes[i + 1])
                {
                    buf.push('\0');
                }
                buf.push(bytes[i + 1]);
                i += 2;
            }
            '\n' => {
                // Only source delimiters form a hard break. The decoded buffer
                // can end in entity-produced spaces/backslashes or an escaped
                // literal backslash; those remain content, not syntax.
                let trailing_spaces = bytes[..i].iter().rev().take_while(|&&ch| ch == ' ').count();
                let hard_backslash = bytes[..i]
                    .iter()
                    .rev()
                    .take_while(|&&ch| ch == '\\')
                    .count()
                    % 2
                    == 1;
                let hard = trailing_spaces >= 2 || hard_backslash;
                if let Some(tracker) = &mut profiler.destinations {
                    let syntax = trailing_spaces + usize::from(hard_backslash);
                    tracker.reading_trim(syntax);
                    tracker.reading_token(
                        bytes,
                        i - syntax..i + 1,
                        if hard {
                            InlineSourceKind::HardBreak
                        } else {
                            InlineSourceKind::SoftBreak
                        },
                        if hard { "\n" } else { " " },
                        if hard {
                            crate::span::ProvenanceRelation::HardBreak
                        } else {
                            crate::span::ProvenanceRelation::SoftBreak
                        },
                    );
                }
                for _ in 0..trailing_spaces {
                    buf.pop();
                }
                if hard_backslash {
                    buf.pop();
                }
                flush(&mut buf, &mut els);
                els.push(InlineEl::Node(if hard {
                    Inline::HardBreak
                } else {
                    Inline::SoftBreak
                }));
                i += 1;
                while i < bytes.len() && (bytes[i] == ' ' || bytes[i] == '\t') {
                    i += 1;
                }
            }
            '`' => {
                let Some(n) = run_len(bytes, i, '`', &mut profiler.inline_work) else {
                    break;
                };
                if profiler
                    .destinations
                    .as_ref()
                    .is_none_or(|tracker| tracker.inline_code_opener_allowed(bytes, i))
                    && let Some(end) =
                        code_runs.find_close(bytes, i + n, n, &mut profiler.inline_work)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.inline_code(bytes, i..end + n);
                    }
                    flush(&mut buf, &mut els);
                    let code = normalize_code_span(&bytes[i + n..end]);
                    let code = if profiler.table_cell_code_escapes && code.contains("\\|") {
                        code.replace("\\|", "|")
                    } else {
                        code
                    };
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_delimited(
                            bytes,
                            i..end + n,
                            InlineSourceKind::Code,
                            &code,
                            "`",
                        );
                    }
                    els.push(InlineEl::Node(Inline::Code(code)));
                    i = end + n;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + n, true);
                    }
                    for _ in 0..n {
                        buf.push('`');
                    }
                    i += n;
                }
            }
            '!' if i + 1 < bytes.len() && bytes[i + 1] == '[' => {
                let close = if context == InlineContext::LinkLabel {
                    bracket_pairs
                        .get_or_insert_with(|| {
                            compute_bracket_pairs(bytes, refs, &mut profiler.inline_work)
                        })
                        .partner(i + 1)
                } else {
                    find_link_label_close(
                        bytes,
                        i,
                        i + 1,
                        refs,
                        &mut profiler.inline_work,
                        &mut unmatched_brackets,
                    )
                };
                if profiler.inline_work.exhausted {
                    break;
                }
                if let Some((alt, dest, title, next, token)) =
                    parse_link_like(bytes, i + 1, close, refs, profiler, true)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.record(bytes, token, &dest);
                    }
                    flush(&mut buf, &mut els);
                    let alt = inlines_to_plain(&alt);
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_delimited(
                            bytes,
                            i..next,
                            InlineSourceKind::Image,
                            &alt,
                            "![",
                        );
                    }
                    els.push(InlineEl::Node(Inline::Image { dest, title, alt }));
                    i = next;
                } else if let Some((alt, dest, title, next)) =
                    parse_reference_link_like(bytes, i + 1, close, refs, profiler, true)
                {
                    flush(&mut buf, &mut els);
                    let alt = inlines_to_plain(&alt);
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_delimited(
                            bytes,
                            i..next,
                            InlineSourceKind::Image,
                            &alt,
                            "![",
                        );
                    }
                    els.push(InlineEl::Node(Inline::Image { dest, title, alt }));
                    i = next;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + 1, true);
                    }
                    buf.push(c);
                    i += 1;
                }
            }
            '[' => {
                // CommonMark forbids links inside links at any nesting level (an
                // inner link wins; the outer brackets stay literal). Images may
                // contain links, but retain their bracket-link provenance after
                // flattening the description. This guard applies to link-forming
                // paths, not the `!` image path above.
                let close = if context == InlineContext::LinkLabel {
                    bracket_pairs
                        .get_or_insert_with(|| {
                            compute_bracket_pairs(bytes, refs, &mut profiler.inline_work)
                        })
                        .partner(i)
                } else {
                    find_link_label_close(
                        bytes,
                        i,
                        i,
                        refs,
                        &mut profiler.inline_work,
                        &mut unmatched_brackets,
                    )
                };
                if profiler.inline_work.exhausted {
                    break;
                }
                if let Some((content, dest, title, next, token)) =
                    parse_link_like(bytes, i, close, refs, profiler, false)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.record(bytes, token.clone(), &dest);
                        tracker.navigation_link(bytes, token, &dest);
                    }
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Link {
                        dest,
                        title,
                        content,
                    }));
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_end(bytes, i..next);
                    }
                    i = next;
                } else if let Some((content, dest, title, next)) =
                    parse_reference_link_like(bytes, i, close, refs, profiler, false)
                {
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Link {
                        dest,
                        title,
                        content,
                    }));
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_end(bytes, i..next);
                    }
                    i = next;
                } else if bytes.get(i + 1) == Some(&'^')
                    && let Some((id, next)) = parse_footnote_ref_id(bytes, i + 2)
                {
                    // Explicit inline/reference targets own caret-prefixed
                    // labels too. Only a failed link candidate can become a
                    // citation; undefined notes remain visible literal text
                    // during rendering, as before.
                    flush(&mut buf, &mut els);
                    if let Some(tracker) = &mut profiler.destinations
                        && tracker.reading_enabled()
                    {
                        tracker.reading_token(
                            bytes,
                            i..next,
                            InlineSourceKind::Footnote,
                            &format!("[^{id}]"),
                            crate::span::ProvenanceRelation::Literal,
                        );
                    }
                    els.push(InlineEl::Node(Inline::FootnoteRef { id }));
                    i = next;
                } else if let Some((html, next)) =
                    parse_inline_html(bytes, i, &mut profiler.inline_work)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.inline_html(bytes, i, &html);
                        tracker.reading_token(
                            bytes,
                            i..next,
                            InlineSourceKind::Html,
                            &html,
                            crate::span::ProvenanceRelation::Literal,
                        );
                    }
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Html(html)));
                    i = next;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + 1, true);
                    }
                    buf.push(c);
                    i += 1;
                }
            }
            '<' => {
                if let Some((label, dest, next)) =
                    parse_autolink(bytes, i, &mut profiler.inline_work)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        let token = i + 1..next - 1;
                        tracker.autolink(bytes, token.clone(), &dest);
                        tracker.reading_token(
                            bytes,
                            token,
                            InlineSourceKind::Text,
                            &label,
                            crate::span::ProvenanceRelation::Literal,
                        );
                        tracker.reading_end(bytes, i..next);
                    }
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Link {
                        dest,
                        title: None,
                        content: vec![Inline::Text(label)],
                    }));
                    i = next;
                } else if let Some((html, next)) =
                    parse_inline_html(bytes, i, &mut profiler.inline_work)
                {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.inline_html(bytes, i, &html);
                        tracker.reading_token(
                            bytes,
                            i..next,
                            InlineSourceKind::Html,
                            &html,
                            crate::span::ProvenanceRelation::Literal,
                        );
                    }
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Html(html)));
                    i = next;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + 1, true);
                    }
                    buf.push(c);
                    i += 1;
                }
            }
            '&' => {
                if let Some((decoded, next)) = parse_character_reference(bytes, i) {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_entity(bytes, i..next, &decoded);
                    }
                    if profiler.protect_punctuation {
                        for ch in decoded.chars() {
                            if crate::smart_punctuation::is_smart_mark(ch) {
                                buf.push('\0');
                            }
                            buf.push(ch);
                        }
                    } else {
                        buf.push_str(&decoded);
                    }
                    i = next;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + 1, true);
                    }
                    buf.push(c);
                    i += 1;
                }
            }
            '$' => {
                let Some(n) = run_len(bytes, i, '$', &mut profiler.inline_work) else {
                    break;
                };
                if n >= 2
                    && let Some((inner, next)) =
                        parse_math_delim(bytes, i, 2, &mut profiler.inline_work)
                {
                    flush(&mut buf, &mut els);
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_delimited(
                            bytes,
                            i..next,
                            InlineSourceKind::DisplayMath,
                            &inner,
                            "$$",
                        );
                    }
                    els.push(InlineEl::Node(Inline::DisplayMath(inner)));
                    i = next;
                    continue;
                }
                if n == 1
                    && let Some((inner, next)) =
                        parse_math_delim(bytes, i, 1, &mut profiler.inline_work)
                {
                    flush(&mut buf, &mut els);
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_delimited(
                            bytes,
                            i..next,
                            InlineSourceKind::Math,
                            &inner,
                            "$",
                        );
                    }
                    els.push(InlineEl::Node(Inline::Math(inner)));
                    i = next;
                    continue;
                }
                if let Some(tracker) = &mut profiler.destinations {
                    tracker.reading_literal(bytes, i..i + 1, true);
                }
                buf.push(c);
                i += 1;
            }
            '*' | '_' | '~' => {
                // Push a delimiter run onto the node list with its
                // source-boundary can_open/can_close flags. The actual pairing
                // into emphasis/strong/strike is deferred to
                // `resolve_emphasis` (the delimiter-stack pass) so that nested and
                // overlapping runs resolve correctly.
                let Some(n) = run_len(bytes, i, c, &mut profiler.inline_work) else {
                    break;
                };
                let before = i.checked_sub(1).map(|idx| bytes[idx]);
                let after = bytes.get(i + n).copied();
                // Strike keeps its source-whitespace boundary rule. Punctuation,
                // including an entity's final `;`, must not prevent a valid pair
                // next to a word. Emphasis retains CommonMark flanking rules.
                let (can_open, can_close) = if c == '~' {
                    (
                        after.is_some_and(|ch| !ch.is_whitespace()),
                        before.is_some_and(|ch| !ch.is_whitespace()),
                    )
                } else {
                    // A link/image label is a slice of the surrounding inline
                    // source, not a new paragraph. Its brackets still flank
                    // edge delimiters: treating either edge as whitespace can
                    // hide a both-opening-and-closing run from the rule of
                    // three, inventing emphasis and removing literal markers
                    // from image descriptions. Interior whitespace retains its
                    // own boundary, and prose keeps its paragraph edges.
                    let before =
                        before.or_else(|| (context == InlineContext::LinkLabel).then_some('['));
                    let after =
                        after.or_else(|| (context == InlineContext::LinkLabel).then_some(']'));
                    emphasis_flanking(before, after, c)
                };
                // This renderer supports double-tilde strikethrough. A longer
                // run is literal, not an opener embedded in a partial run.
                let supported_run = c != '~' || n == 2;
                if supported_run && (can_open || can_close) {
                    flush(&mut buf, &mut els);
                    let capture = profiler
                        .destinations
                        .as_mut()
                        .and_then(|tracker| tracker.reading_literal(bytes, i..i + n, false));
                    els.push(InlineEl::Delim {
                        ch: c,
                        count: n,
                        orig: n,
                        can_open,
                        can_close,
                        capture,
                    });
                    has_emphasis_delimiters = true;
                } else {
                    // An inert run (e.g. an intraword `_`) is literal text.
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + n, true);
                    }
                    for _ in 0..n {
                        buf.push(c);
                    }
                }
                i += n;
            }
            _ => {
                let mut bare_autolink = None;
                if context == InlineContext::Prose && inline_chars_maybe_bare_url_start(bytes, i) {
                    bare_autolink = parse_bare_url_autolink(bytes, i, &mut profiler.inline_work);
                }
                if bare_autolink.is_none()
                    && maybe_bare_email
                    && inline_char_maybe_bare_email_start(c)
                {
                    bare_autolink =
                        parse_bare_protocol_autolink(bytes, i, &mut profiler.inline_work).or_else(
                            || parse_bare_email_autolink(bytes, i, &mut profiler.inline_work),
                        );
                }
                if let Some((label, dest, next)) = bare_autolink {
                    if let Some(tracker) = &mut profiler.destinations {
                        let token = i..next;
                        tracker.autolink(bytes, token.clone(), &dest);
                        tracker.reading_token(
                            bytes,
                            token,
                            InlineSourceKind::Text,
                            &label,
                            crate::span::ProvenanceRelation::Literal,
                        );
                        tracker.reading_end(bytes, i..next);
                    }
                    flush(&mut buf, &mut els);
                    els.push(InlineEl::Node(Inline::Link {
                        dest,
                        title: None,
                        content: vec![Inline::Text(label)],
                    }));
                    i = next;
                } else {
                    if let Some(tracker) = &mut profiler.destinations {
                        tracker.reading_literal(bytes, i..i + 1, true);
                    }
                    buf.push(c);
                    i += 1;
                }
            }
        }
    }
    profiler.inline_work.depth -= 1;
    if outermost {
        profiler.inline_work.math_delimiters.clear();
    }
    if profiler.inline_work.exhausted {
        if outermost {
            profiler.destination_rollback(destination_mark);
            return record_plain_inline_chars_parse(bytes, profiler, started);
        }
        return Vec::new();
    }
    // Only the enclosing prose run ends at a paragraph boundary. A link or
    // image label ends at `]`, so its trailing spaces remain display content.
    // Count source spaces here so decoded character references stay literal.
    if context == InlineContext::Prose {
        let trailing_spaces = bytes.iter().rev().take_while(|&&ch| ch == ' ').count();
        if let Some(tracker) = &mut profiler.destinations {
            tracker.reading_trim(trailing_spaces);
        }
        for _ in 0..trailing_spaces {
            buf.pop();
        }
    }
    flush(&mut buf, &mut els);
    let resolver_allocations = if has_emphasis_delimiters {
        bytes.len()
    } else {
        0
    };
    let out = if has_emphasis_delimiters {
        let (out, limit) = resolve_emphasis(els, profiler.destinations.as_mut());
        if let Some(limit) = limit {
            profiler.inline_work.limit.get_or_insert(limit);
        }
        out
    } else {
        finish_inline_elements_without_delimiters(els)
    };
    profiler.record_since(
        "inline_parse",
        bytes.len(),
        byte_len,
        2 + resolver_allocations + out.len(),
        INLINE_PARSE_NOTES,
        started,
    );
    out
}

fn inline_tree_node_count(inlines: &[Inline]) -> usize {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Emphasis(content)
            | Inline::Strong(content)
            | Inline::Strikethrough(content) => 1 + inline_tree_node_count(content),
            Inline::Link { content, .. } => 1 + inline_tree_node_count(content),
            Inline::Text(_)
            | Inline::Code(_)
            | Inline::Math(_)
            | Inline::DisplayMath(_)
            | Inline::Image { .. }
            | Inline::FootnoteRef { .. }
            | Inline::SoftBreak
            | Inline::HardBreak
            | Inline::Html(_) => 1,
        })
        .sum()
}

#[inline(always)]
fn inline_chars_maybe_bare_url_start(chars: &[char], idx: usize) -> bool {
    match chars.get(idx) {
        Some('h' | 'H') => {
            starts_with_ascii_chars_ignore_case(chars, idx, b"http://")
                || starts_with_ascii_chars_ignore_case(chars, idx, b"https://")
        }
        Some('w' | 'W') => starts_with_ascii_chars_ignore_case(chars, idx, b"www."),
        _ => false,
    }
}

#[inline(always)]
const fn inline_char_maybe_bare_email_start(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+')
}

/// One element of the flat inline token list built before emphasis resolution.
enum InlineEl {
    /// A run of plain text (entities already decoded, escapes already applied).
    Text(String),
    /// A finalized inline that emphasis processing treats as opaque (code,
    /// links, images, autolinks, raw HTML, breaks, and emphasis/strong/strike
    /// subtrees produced by `resolve_emphasis` itself).
    Node(Inline),
    /// An unresolved run of `*`, `_`, or `~~` delimiters.
    Delim {
        ch: char,
        /// Remaining (not yet consumed) delimiter characters.
        count: usize,
        /// Original run length, used for the CommonMark "rule of three".
        orig: usize,
        can_open: bool,
        can_close: bool,
        capture: Option<usize>,
    },
}

/// CommonMark left/right-flanking classification for an emphasis run.
///
/// Returns `(can_open, can_close)`. `before`/`after` are the characters
/// immediately adjacent to the run (the start and end of the text count as
/// whitespace). For `_`, the additional intraword rule applies so that
/// `foo_bar` stays literal while `_foo_` opens/closes emphasis.
fn emphasis_flanking(before: Option<char>, after: Option<char>, ch: char) -> (bool, bool) {
    // CommonMark 0.31.2 counts an ASCII punctuation character OR any Unicode P
    // (punctuation) or S (symbol) code point as "punctuation" for flanking, so a
    // symbol like `£`/`€` adjacent to a delimiter suppresses emphasis just like
    // ASCII punctuation does.
    let before_ws = before.is_none_or(char::is_whitespace);
    let before_punct = before.is_some_and(unicode_punct::is_unicode_punctuation);
    let after_ws = after.is_none_or(char::is_whitespace);
    let after_punct = after.is_some_and(unicode_punct::is_unicode_punctuation);

    let left_flanking = !after_ws && (!after_punct || before_ws || before_punct);
    let right_flanking = !before_ws && (!before_punct || after_ws || after_punct);

    if ch == '_' {
        let can_open = left_flanking && (!right_flanking || before_punct);
        let can_close = right_flanking && (!left_flanking || after_punct);
        (can_open, can_close)
    } else {
        (left_flanking, right_flanking)
    }
}

/// Append text to `out`, merging with a trailing `Text` node when possible so the
/// resolved inline sequence keeps adjacent literal runs coalesced.
fn push_inline_text(out: &mut Vec<Inline>, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(Inline::Text(t)) = out.last_mut() {
        t.push_str(s);
    } else {
        out.push(Inline::Text(s.to_string()));
    }
}

/// Move an element's content into `out` without cloning. Unmatched delimiter
/// runs degrade to their literal characters.
fn emit_inline_el_owned(el: InlineEl, out: &mut Vec<Inline>) {
    match el {
        InlineEl::Text(s) => {
            if s.is_empty() {
                return;
            }
            if let Some(Inline::Text(t)) = out.last_mut() {
                t.push_str(&s);
            } else {
                out.push(Inline::Text(s));
            }
        }
        InlineEl::Node(inl) => out.push(inl),
        InlineEl::Delim { ch, count, .. } => {
            let mut s = String::with_capacity(count);
            for _ in 0..count {
                s.push(ch);
            }
            push_inline_text(out, &s);
        }
    }
}

fn finish_inline_elements_without_delimiters(els: Vec<InlineEl>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(els.len());
    for el in els {
        emit_inline_el_owned(el, &mut out);
    }
    out
}

#[derive(Clone, Copy)]
struct EmphasisNode {
    prev: Option<usize>,
    next: Option<usize>,
    node_depth: usize,
}

struct EmphasisArena {
    nodes: Vec<EmphasisNode>,
}

impl EmphasisArena {
    fn new(n: usize) -> Self {
        let mut nodes = Vec::with_capacity(n);
        for i in 0..n {
            nodes.push(EmphasisNode {
                prev: i.checked_sub(1),
                next: if i + 1 < n { Some(i + 1) } else { None },
                node_depth: 1,
            });
        }
        Self { nodes }
    }

    #[inline(always)]
    fn unlink(&mut self, x: usize, head: &mut Option<usize>) {
        let p = self.nodes[x].prev;
        let nx = self.nodes[x].next;
        match p {
            Some(pp) => self.nodes[pp].next = nx,
            None => *head = nx,
        }
        if let Some(nn) = nx {
            self.nodes[nn].prev = p;
        }
    }
}

/// Resolve a flat token list into a nested inline tree using the CommonMark
/// "process emphasis" delimiter-stack algorithm, then linearize what remains.
fn resolve_emphasis(
    els: Vec<InlineEl>,
    tracker: Option<&mut destinations::DestinationTracker>,
) -> (Vec<Inline>, Option<InlineLimit>) {
    let n = els.len();
    let mut els = els;
    let mut arena = EmphasisArena::new(n);
    let mut head: Option<usize> = (n > 0).then_some(0);

    let limit = process_emphasis(&mut els, &mut arena, &mut head, tracker);

    let mut out = Vec::new();
    let mut idx = head;
    while let Some(k) = idx {
        let next_idx = arena.nodes[k].next;
        let taken = std::mem::replace(&mut els[k], InlineEl::Text(String::new()));
        emit_inline_el_owned(taken, &mut out);
        idx = next_idx;
    }
    (out, limit)
}

/// Defensive bound on emphasis/strong/strike nesting depth. Real prose never nests
/// inline emphasis more than a handful deep; a pathological run like
/// `***…***x***…***` would otherwise build a tree thousands of levels deep,
/// which overflows the stack when it is later rendered or dropped (recursive
/// descent over `Inline`). Past this cap we stop wrapping and leave the surplus
/// delimiters as literal text — mirroring [`MAX_BLOCK_NESTING_DEPTH`].
const MAX_INLINE_NESTING_DEPTH: usize = 1000;
const OPENERS_BOTTOM_SLOTS_PER_CHAR: usize = 6;
const OPENERS_BOTTOM_LEN: usize = OPENERS_BOTTOM_SLOTS_PER_CHAR * 3;

fn opener_bottom_index(ch: char, slot: usize) -> usize {
    debug_assert!(matches!(ch, '*' | '_' | '~'));
    debug_assert!(slot < OPENERS_BOTTOM_SLOTS_PER_CHAR);
    let character = match ch {
        '*' => 0,
        '_' => 1,
        _ => 2,
    };
    character * OPENERS_BOTTOM_SLOTS_PER_CHAR + slot
}

/// The CommonMark "process emphasis" pass: walk closers left to right, match each
/// to the nearest compatible opener honoring the rule of three, and wrap the
/// enclosed nodes in `Strong` (2 delimiters), `Emphasis` (1 delimiter), or
/// `Strikethrough` (2 tildes).
fn process_emphasis(
    els: &mut [InlineEl],
    arena: &mut EmphasisArena,
    head: &mut Option<usize>,
    mut tracker: Option<&mut destinations::DestinationTracker>,
) -> Option<InlineLimit> {
    // Inclusive source-order lower bounds, one for each closer class. A
    // failed search rules out every earlier token, even if a subsequent
    // match wraps or removes the token just before the failed closer.
    let mut openers_bottom = [0; OPENERS_BOTTOM_LEN];
    let step_budget = els.len().saturating_mul(64).max(4096);
    let mut steps: usize = 0;
    let mut ci = *head;
    let mut limit = None;

    while let Some(c) = ci {
        let (cch, closer_can_open, corig) = match &els[c] {
            InlineEl::Delim {
                ch,
                can_close,
                can_open,
                orig,
                ..
            } if *can_close => (*ch, *can_open, *orig),
            _ => {
                ci = arena.nodes[c].next;
                continue;
            }
        };
        let slot = (if closer_can_open { 3 } else { 0 }) + (corig % 3);
        let bottom_idx = opener_bottom_index(cch, slot);
        let bound = openers_bottom[bottom_idx];

        // Walk back to the nearest opener of the same char that is not rejected
        // by the rule of three.
        let mut opener_idx = arena.nodes[c].prev;
        let mut found: Option<usize> = None;
        while let Some(o) = opener_idx {
            steps += 1;
            if steps > step_budget {
                return Some(InlineLimit::EmphasisWork);
            }
            if o < bound {
                break;
            }
            if let InlineEl::Delim {
                ch,
                can_open,
                can_close,
                orig,
                ..
            } = &els[o]
                && *ch == cch
                && *can_open
            {
                // Rule of three: if either delimiter can both open and close, the
                // summed run lengths must not be a multiple of 3 unless both are.
                let odd_match = cch != '~'
                    && (closer_can_open || *can_close)
                    && (*orig + corig) % 3 == 0
                    && !(*orig % 3 == 0 && corig % 3 == 0);
                if !odd_match {
                    found = Some(o);
                    break;
                }
            }
            opener_idx = arena.nodes[o].prev;
        }

        let Some(o) = found else {
            // This closer may itself open a later span.
            openers_bottom[bottom_idx] = c;
            ci = arena.nodes[c].next;
            continue;
        };

        // Same-character maximal runs have at least one item between them.
        // Reuse its slot for the wrapper so every live index stays in source
        // order, even when the entire intermediate prefix consists of styles.
        let Some(first) = arena.nodes[o].next.filter(|&index| index < c) else {
            ci = arena.nodes[c].next;
            continue;
        };
        let ocount = match &els[o] {
            InlineEl::Delim { count, .. } => *count,
            _ => 0,
        };
        let ccount = match &els[c] {
            InlineEl::Delim { count, .. } => *count,
            _ => 0,
        };
        let use_delims = if ocount >= 2 && ccount >= 2 { 2 } else { 1 };

        let mut max_child_depth = 0usize;
        let mut m = Some(first);
        while let Some(mi) = m.filter(|&mi| mi != c) {
            max_child_depth = max_child_depth.max(arena.nodes[mi].node_depth);
            m = arena.nodes[mi].next;
        }
        if max_child_depth >= MAX_INLINE_NESTING_DEPTH {
            limit.get_or_insert(InlineLimit::EmphasisDepth);
            ci = arena.nodes[c].next;
            continue;
        }

        // Collect and consume the nodes strictly between opener and closer.
        let mut content: Vec<Inline> = Vec::new();
        let mut m = Some(first);
        while let Some(mi) = m {
            if mi == c {
                break;
            }
            let nxt = arena.nodes[mi].next;
            let taken = std::mem::replace(&mut els[mi], InlineEl::Text(String::new()));
            emit_inline_el_owned(taken, &mut content);
            m = nxt;
        }
        let node = if cch == '~' {
            Inline::Strikethrough(content)
        } else if use_delims == 2 {
            Inline::Strong(content)
        } else {
            Inline::Emphasis(content)
        };

        if let InlineEl::Delim { count, capture, .. } = &mut els[o] {
            *count -= use_delims;
            if let Some(tracker) = &mut tracker {
                tracker.reading_consume_delimiter(*capture, use_delims, true);
            }
        }
        if let InlineEl::Delim { count, capture, .. } = &mut els[c] {
            *count -= use_delims;
            if let Some(tracker) = &mut tracker {
                tracker.reading_consume_delimiter(*capture, use_delims, false);
            }
        }

        // Splice the new node between the (possibly shortened) opener and closer.
        els[first] = InlineEl::Node(node);
        arena.nodes[first].node_depth = max_child_depth + 1;
        arena.nodes[first].next = Some(c);
        arena.nodes[c].prev = Some(first);

        if matches!(&els[o], InlineEl::Delim { count, .. } if *count == 0) {
            arena.unlink(o, head);
        }
        if matches!(&els[c], InlineEl::Delim { count, .. } if *count == 0) {
            let after = arena.nodes[c].next;
            arena.unlink(c, head);
            ci = after;
        } else {
            ci = Some(c);
        }
    }
    limit
}

#[inline(always)]
fn run_len(chars: &[char], i: usize, ch: char, work: &mut InlineWorkBudget) -> Option<usize> {
    let count = chars[i..].iter().take_while(|&&c| c == ch).count();
    work.charge(count).then_some(count)
}

/// Each tokenizer or bracket scan advances monotonically through its own slice.
/// Once a search has reached EOF, the last maximal run of each length tells us
/// which later openers are literal without rescanning the suffix. Storage is
/// proportional to the number of distinct run lengths. Ordinary matched spans
/// with no intervening backtick runs need no allocation.
#[derive(Default)]
struct CodeSpanSearch {
    last_run: HashMap<usize, usize>,
    scanned_to_end: bool,
}

impl CodeSpanSearch {
    fn find_close(
        &mut self,
        chars: &[char],
        from: usize,
        n: usize,
        work: &mut InlineWorkBudget,
    ) -> Option<usize> {
        if self.scanned_to_end && self.last_run.get(&n).is_none_or(|&last| last < from) {
            return None;
        }
        let mut i = from;
        while i < chars.len() {
            if chars[i] == '`' {
                let run = run_len(chars, i, '`', work)?;
                if run == n {
                    return work.charge(i - from).then_some(i);
                }
                if !self.scanned_to_end {
                    self.last_run.insert(run, i);
                }
                i += run;
            } else {
                i += 1;
            }
        }
        work.charge(i - from);
        self.scanned_to_end = true;
        None
    }
}

fn normalize_code_span(chars: &[char]) -> String {
    // CommonMark: each line ending becomes one ASCII space. Strip one leading
    // and trailing space unless the resulting span consists entirely of ASCII
    // spaces. Tabs and Unicode whitespace are code content, so they do not
    // qualify for that exception. Materialize the normalized String only once.
    let strip = chars.len() >= 2
        && matches!(chars[0], ' ' | '\n')
        && matches!(chars[chars.len() - 1], ' ' | '\n')
        && chars.iter().any(|c| !matches!(c, ' ' | '\n'));
    let body = if strip {
        &chars[1..chars.len() - 1]
    } else {
        chars
    };
    if body.contains(&'\n') {
        body.iter()
            .map(|&c| if c == '\n' { ' ' } else { c })
            .collect()
    } else {
        body.iter().collect()
    }
}

/// The math grammar deliberately excludes only ASCII space, tab and line
/// endings at delimiter edges; Unicode whitespace remains TeX content. A closing
/// single dollar cannot precede an ASCII digit, so prices remain prose. Share
/// these rules between character-based inline parsing and byte-based table
/// boundaries, so a formula cannot be split before the inline parser sees it.
fn math_delimiter_content_start<T: Copy + Into<u32>>(
    units: &[T],
    start: usize,
    run: usize,
    want: usize,
) -> Option<usize> {
    if run != want || !matches!(want, 1 | 2) {
        return None;
    }
    let after = start + want;
    units
        .get(after)
        .filter(|&&unit| !matches!(unit.into(), 0x20 | 0x09 | 0x0a))
        .map(|_| after)
}

fn math_delimiter_can_close<T: Copy + Into<u32>>(
    units: &[T],
    start: usize,
    run: usize,
    want: usize,
) -> bool {
    run == want
        && matches!(want, 1 | 2)
        && start > 0
        && !matches!(units[start - 1].into(), 0x20 | 0x09 | 0x0a)
        && (want != 1
            || !units
                .get(start + run)
                .is_some_and(|&unit| matches!(unit.into(), 0x30..=0x39)))
}

/// Sparse dollar runs with their next visible closing candidates. Complete,
/// unescaped TeX groups are opaque to a formula opened before the group: a
/// nested $...$ island in \text{...} cannot close its containing formula.
///
/// Build the group pairs and runs once, then walk backwards. Entering a paired
/// closing brace saves the outside candidates; its opening brace restores
/// them. Runs inside the group retain their own candidates, so a dollar opened
/// inside an ordinary prose brace still sees the rest of its source. Unmatched
/// braces never hide later prices, formulas, links or table separators.
#[derive(Default)]
struct MathDelimiterIndex {
    runs: Vec<MathDelimiterRun>,
}

struct MathDelimiterRun {
    start: usize,
    end: usize,
    next: [Option<usize>; 3],
    can_close: bool,
    after_pipe: bool,
    starts_cell: bool,
}

enum MathDelimiterEvent {
    Open(bool),
    Close,
    Run(usize, usize),
}

impl MathDelimiterIndex {
    fn new<T: Copy + Into<u32>>(units: &[T]) -> Self {
        let mut index = Self::default();
        if !units.iter().any(|&unit| unit.into() == 0x24) {
            return index;
        }
        let mut events = Vec::new();
        let mut braces = Vec::new();
        let mut pos = 0;
        let mut last_pipe = None;
        while pos < units.len() {
            match units[pos].into() {
                0x5c => pos += usize::from(pos + 1 < units.len()) + 1,
                0x24 => {
                    let start = pos;
                    while pos < units.len() && units[pos].into() == 0x24 {
                        pos += 1;
                    }
                    let width = pos - start;
                    let after_pipe = start > 0 && last_pipe == Some(start - 1);
                    let starts_cell = after_pipe
                        && units.get(pos).is_some_and(|&unit| {
                            matches!(unit.into(), 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 0x5c | 0x80..)
                        });
                    let run = index.runs.len();
                    index.runs.push(MathDelimiterRun {
                        start,
                        end: pos,
                        next: [None; 3],
                        can_close: math_delimiter_can_close(units, start, width, width),
                        after_pipe,
                        starts_cell,
                    });
                    events.push(MathDelimiterEvent::Run(run, width));
                }
                0x7b => {
                    braces.push(events.len());
                    events.push(MathDelimiterEvent::Open(false));
                    pos += 1;
                }
                0x7d => {
                    if let Some(open) = braces.pop() {
                        events[open] = MathDelimiterEvent::Open(true);
                        events.push(MathDelimiterEvent::Close);
                    }
                    pos += 1;
                }
                unit => {
                    if unit == 0x7c {
                        last_pipe = Some(pos);
                    }
                    pos += 1;
                }
            }
        }
        let mut next = [None; 3];
        let mut outside = Vec::new();
        for event in events.into_iter().rev() {
            match event {
                MathDelimiterEvent::Close => outside.push(next),
                MathDelimiterEvent::Open(true) => {
                    if let Some(saved) = outside.pop() {
                        next = saved;
                    }
                }
                MathDelimiterEvent::Open(false) => {}
                MathDelimiterEvent::Run(run, width) => {
                    index.runs[run].next = next;
                    if matches!(width, 1 | 2) {
                        next[width - 1] = Some(run);
                        if width == 2 && index.runs[run].can_close {
                            next[2] = Some(run);
                        }
                    }
                }
            }
        }
        index
    }

    fn close_after<T: Copy + Into<u32>>(
        &self,
        units: &[T],
        after: usize,
        width: usize,
        table: bool,
    ) -> Option<usize> {
        // Longer runs can expose their final one- or two-dollar suffix as an
        // opener after literal prefixes. Both suffixes share the same end.
        // Only an entire one- or two-dollar run can be a closing candidate.
        let opener = self.runs.binary_search_by_key(&after, |run| run.end).ok()?;
        let lane = if width == 2 && !table { 2 } else { width - 1 };
        let close = &self.runs[self.runs[opener].next[lane]?];
        if close.start <= after || !close.can_close || (table && close.starts_cell) {
            return None;
        }
        let numeric_opener = width == 1
            && (units
                .get(after)
                .is_some_and(|&unit| matches!(unit.into(), 0x30..=0x39))
                || (units
                    .get(after)
                    .is_some_and(|&unit| matches!(unit.into(), 0x2b | 0x2d))
                    && units
                        .get(after + 1)
                        .is_some_and(|&unit| matches!(unit.into(), 0x30..=0x39))));
        // Preserve the table-specific preference for separate price cells:
        // $12|$|x|$ must not become one formula spanning multiple columns.
        (!(table && numeric_opener && close.after_pipe)).then_some(close.start)
    }
}

fn indexed_math_delim(
    chars: &[char],
    after: usize,
    want: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, usize)> {
    let key = (chars.as_ptr() as usize, chars.len());
    if !work.math_delimiters.contains_key(&key) {
        // Account for the dollar check, forward scan and reverse event walk
        // before allocating, including a long prose prefix before the opener.
        if !work.charge(chars.len().saturating_mul(3)) {
            return None;
        }
        work.math_delimiters
            .insert(key, MathDelimiterIndex::new(chars));
    }
    let index = work.math_delimiters.get(&key)?;
    let comparisons = index.runs.len().checked_ilog2().unwrap_or(0) as usize + 1;
    let close = index.close_after(chars, after, want, false);
    if !work.charge(comparisons) {
        return None;
    }
    let end = close?;
    if !work.charge(end - after) {
        return None;
    }
    Some((chars[after..end].iter().collect(), end + want))
}

/// Parse a math delimiter run $ or $$, returning inner TeX text and next index.
fn parse_math_delim(
    chars: &[char],
    i: usize,
    want: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, usize)> {
    let open_run = run_len(chars, i, '$', work)?;
    let after = math_delimiter_content_start(chars, i, open_run, want)?;
    let mut j = after;
    let mut found = None;
    while j < chars.len() {
        if chars[j] == '\\' && j + 1 < chars.len() {
            j += 2;
            continue;
        }
        if chars[j] == '{' {
            // Most formulas need no index. Once a candidate encounters a group,
            // share one bounded index with subsequent probes of this same slice.
            if !work.charge(j - after) {
                return None;
            }
            return indexed_math_delim(chars, after, want, work);
        }
        if chars[j] == '$' {
            let run = run_len(chars, j, '$', work)?;
            if j > after && math_delimiter_can_close(chars, j, run, want) {
                found = Some(j);
                break;
            }
            // An unmatched price cannot borrow a later formula's closing
            // dollar. Complete groups are handled by the index above.
            if want == 1 && run == 1 {
                break;
            }
            j += run;
        } else {
            j += 1;
        }
    }
    if !work.charge(j - after) {
        return None;
    }
    let end = found?;
    let inner: String = chars[after..end].iter().collect();
    Some((inner, end + want))
}

/// True when `inlines` contain a link at any nesting depth. CommonMark bans
/// links inside links, so a candidate link whose text contains one must not form
/// (the inner link wins). Recurses through emphasis/strong/strikethrough; images
/// carry only flattened alt text, so they can never hold an inline link.
fn contains_link(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inl| match inl {
        Inline::Link { .. } => true,
        Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strikethrough(c) => contains_link(c),
        _ => false,
    })
}

fn skip_link_whitespace(chars: &[char], i: &mut usize) {
    let mut saw_newline = false;
    while *i < chars.len() {
        match chars[*i] {
            ' ' | '\t' => {
                *i += 1;
            }
            '\n' => {
                if saw_newline {
                    break;
                }
                saw_newline = true;
                *i += 1;
            }
            _ => break,
        }
    }
}

/// A parsed inline link or image: content, destination, title, end index, source span.
type LinkLikeParse = (Vec<Inline>, String, Option<String>, usize, Range<usize>);

/// The destination/title suffix of an inline link or image. Both bracket
/// matching and AST construction use this grammar, so punctuation in an accepted
/// destination or title cannot become brackets, code, or mathematics in its label.
struct InlineLinkTarget {
    dest: String,
    title: Option<String>,
    next: usize,
    token: Range<usize>,
}

fn parse_inline_link_target(
    chars: &[char],
    close: usize,
    work: &mut InlineWorkBudget,
) -> Option<InlineLinkTarget> {
    if chars.get(close) != Some(&']') || chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut k = close + 2;
    let target = (|| {
        skip_link_whitespace(chars, &mut k);
        let destination_start = k;
        let mut destination_end = k;
        let (dest, title) = if chars.get(k) == Some(&')') {
            (String::new(), None)
        } else {
            let dest = parse_link_destination(chars, &mut k)?;
            destination_end = k;
            let spaces_start = k;
            skip_link_whitespace(chars, &mut k);
            let title = if chars.get(k) == Some(&')') {
                None
            } else {
                if k == spaces_start {
                    return None;
                }
                let title = parse_link_title(chars, &mut k)?;
                skip_link_whitespace(chars, &mut k);
                Some(title)
            };
            (dest, title)
        };
        if chars.get(k) != Some(&')') {
            return None;
        }
        Some(InlineLinkTarget {
            dest,
            title,
            next: k + 1,
            token: destination_start..destination_end,
        })
    })();
    // Include failed destination/title scans and all interstitial whitespace.
    // A rejected suffix remains ordinary source, but retrying it is never free.
    work.charge(k.saturating_sub(close).saturating_add(1))
        .then_some(target)
        .flatten()
}

/// Parse `[content](dest "title")` starting at the `[`.
fn parse_link_like(
    chars: &[char],
    i: usize,
    close: Option<usize>,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    image: bool,
) -> Option<LinkLikeParse> {
    if chars.get(i) != Some(&'[') {
        return None;
    }
    let close = close?;
    let target = parse_inline_link_target(chars, close, &mut profiler.inline_work)?;
    let mark = profiler.destination_mark();
    let previous_limit = profiler.inline_work.limit;
    let previous_bracket_link = std::mem::take(&mut profiler.inline_bracket_link);
    let previous_protect = profiler.protect_punctuation;
    if image {
        profiler.protect_punctuation = false;
    }
    let content = parse_inlines_chars_nested(
        &chars[i + 1..close],
        refs,
        InlineContext::LinkLabel,
        profiler,
    );
    profiler.protect_punctuation = previous_protect;
    let nested_link = !image && (profiler.inline_bracket_link || contains_link(&content));
    profiler.inline_bracket_link =
        previous_bracket_link || (!nested_link && (profiler.inline_bracket_link || !image));
    if nested_link {
        profiler.destination_rollback(mark);
        if !profiler.inline_work.exhausted {
            profiler.inline_work.limit = previous_limit;
        }
    } else if image {
        profiler.destination_tokens_rollback(mark);
    }
    if nested_link {
        return None;
    }
    Some((
        content,
        target.dest,
        target.title,
        target.next,
        target.token,
    ))
}

fn parse_link_destination(chars: &[char], i: &mut usize) -> Option<String> {
    if chars.get(*i) == Some(&'<') {
        parse_angle_link_destination(chars, i)
    } else {
        parse_bare_link_destination(chars, i)
    }
}

fn parse_angle_link_destination(chars: &[char], i: &mut usize) -> Option<String> {
    if chars.get(*i) != Some(&'<') {
        return None;
    }
    *i += 1;
    let mut dest = String::new();
    while let Some(&ch) = chars.get(*i) {
        match ch {
            '>' => {
                *i += 1;
                return Some(dest);
            }
            '\n' | '<' => return None,
            '\\' if chars.get(*i + 1).is_some_and(|&next| is_ascii_punct(next)) => {
                dest.push(chars[*i + 1]);
                *i += 2;
            }
            '&' => {
                if let Some((decoded, next)) = parse_character_reference(chars, *i) {
                    dest.push_str(&decoded);
                    *i = next;
                } else {
                    dest.push(ch);
                    *i += 1;
                }
            }
            _ => {
                dest.push(ch);
                *i += 1;
            }
        }
    }
    None
}

fn parse_bare_link_destination(chars: &[char], i: &mut usize) -> Option<String> {
    let mut dest = String::new();
    let mut paren_depth = 0usize;

    while let Some(&ch) = chars.get(*i) {
        match ch {
            ')' if paren_depth == 0 => break,
            ')' => {
                paren_depth -= 1;
                dest.push(ch);
                *i += 1;
            }
            '(' => {
                paren_depth += 1;
                dest.push(ch);
                *i += 1;
            }
            ch if ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' => break,
            ch if ch.is_ascii_control() => return None,
            '\\' if chars.get(*i + 1).is_some_and(|&next| is_ascii_punct(next)) => {
                dest.push(chars[*i + 1]);
                *i += 2;
            }
            '&' => {
                if let Some((decoded, next)) = parse_character_reference(chars, *i) {
                    dest.push_str(&decoded);
                    *i = next;
                } else {
                    dest.push(ch);
                    *i += 1;
                }
            }
            _ => {
                dest.push(ch);
                *i += 1;
            }
        }
    }

    if paren_depth == 0 && !dest.is_empty() {
        Some(dest)
    } else {
        None
    }
}

fn parse_link_title(chars: &[char], i: &mut usize) -> Option<String> {
    let (open, close) = match chars.get(*i).copied()? {
        '"' => ('"', '"'),
        '\'' => ('\'', '\''),
        '(' => ('(', ')'),
        _ => return None,
    };
    if chars.get(*i) != Some(&open) {
        return None;
    }
    *i += 1;

    let mut title = String::new();
    let mut saw_newline = false;
    while let Some(&ch) = chars.get(*i) {
        match ch {
            c if c == close => {
                *i += 1;
                return Some(title);
            }
            '(' if open == '(' => return None,
            '\n' => {
                if saw_newline {
                    return None;
                }
                saw_newline = true;
                title.push(ch);
                *i += 1;
            }
            '\\' if chars.get(*i + 1).is_some_and(|&next| is_ascii_punct(next)) => {
                saw_newline = false;
                title.push(chars[*i + 1]);
                *i += 2;
            }
            '&' => {
                saw_newline = false;
                if let Some((decoded, next)) = parse_character_reference(chars, *i) {
                    title.push_str(&decoded);
                    *i = next;
                } else {
                    title.push(ch);
                    *i += 1;
                }
            }
            _ => {
                if !is_space_or_tab(ch) {
                    saw_newline = false;
                }
                title.push(ch);
                *i += 1;
            }
        }
    }
    None
}

/// CommonMark caps a link reference label at 999 characters inside the brackets.
/// Rejecting longer candidates in O(1) — before collecting/normalizing them —
/// keeps a bracket-heavy line linear instead of quadratic (each `[` would
/// otherwise collect its whole bracket span just to fail the lookup).
const MAX_REFERENCE_LABEL_LEN: usize = 999;

/// A reference label is literal source with escaped brackets, not an inline
/// label: backticks and other markup never hide its closing bracket. A malformed
/// or overlong following label does not prevent a preceding shortcut reference.
fn scan_reference_label(
    chars: &[char],
    open: usize,
    work: &mut InlineWorkBudget,
) -> Option<(Range<usize>, usize)> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let start = open + 1;
    let mut i = start;
    let mut found = None;
    while i < chars.len() && i - start <= MAX_REFERENCE_LABEL_LEN {
        match chars[i] {
            ']' => {
                found = Some((start..i, i + 1));
                break;
            }
            '[' => break,
            '\\' if chars.get(i + 1).is_some() => i += 2,
            _ => i += 1,
        }
    }
    work.charge(i.saturating_sub(open).saturating_add(1))
        .then_some(found)
        .flatten()
}

fn reference_label_key(label: &[char], work: &mut InlineWorkBudget) -> Option<String> {
    if label.len() > MAX_REFERENCE_LABEL_LEN || !work.charge(label.len().saturating_mul(2)) {
        return None;
    }
    normalize_reference_label_chars(label)
}

fn reference_link_target<'a>(
    chars: &[char],
    open: usize,
    close: usize,
    refs: &'a ReferenceMap,
    work: &mut InlineWorkBudget,
) -> Option<(&'a LinkReference, usize)> {
    if refs.is_empty() {
        return None;
    }
    if let Some((label, next)) = scan_reference_label(chars, close + 1, work) {
        let label = if label.is_empty() {
            reference_label_key(&chars[open + 1..close], work)?
        } else {
            reference_label_key(&chars[label], work)?
        };
        // A syntactically complete full/collapsed reference owns its label even
        // if unresolved. Only malformed following labels allow shortcut fallback.
        return refs.get(&label).map(|reference| (reference, next));
    }
    let label = reference_label_key(&chars[open + 1..close], work)?;
    refs.get(&label).map(|reference| (reference, close + 1))
}

fn parse_reference_link_like(
    chars: &[char],
    i: usize,
    close: Option<usize>,
    refs: &ReferenceMap,
    profiler: &mut ParseProfiler,
    image: bool,
) -> Option<(Vec<Inline>, String, Option<String>, usize)> {
    if chars.get(i) != Some(&'[') {
        return None;
    }
    let close = close?;
    let (reference, next) =
        reference_link_target(chars, i, close, refs, &mut profiler.inline_work)?;
    let mark = profiler.destination_mark();
    let previous_limit = profiler.inline_work.limit;
    let previous_bracket_link = std::mem::take(&mut profiler.inline_bracket_link);
    let previous_protect = profiler.protect_punctuation;
    if image {
        profiler.protect_punctuation = false;
    }
    let content = parse_inlines_chars_nested(
        &chars[i + 1..close],
        refs,
        InlineContext::LinkLabel,
        profiler,
    );
    profiler.protect_punctuation = previous_protect;
    let nested_link = !image && (profiler.inline_bracket_link || contains_link(&content));
    profiler.inline_bracket_link =
        previous_bracket_link || (!nested_link && (profiler.inline_bracket_link || !image));
    if nested_link {
        profiler.destination_rollback(mark);
        if !profiler.inline_work.exhausted {
            profiler.inline_work.limit = previous_limit;
        }
    } else if image {
        profiler.destination_tokens_rollback(mark);
    }
    if nested_link {
        return None;
    }
    if let Some(tracker) = &mut profiler.destinations {
        tracker.reference_use(chars, i, close, next);
    }
    let destination = reference.dest.clone();
    if !image && let Some(tracker) = &mut profiler.destinations {
        tracker.navigation_reference(&destination, reference.source.clone());
    }
    Some((content, destination, reference.title.clone(), next))
}

fn parse_autolink(
    chars: &[char],
    i: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, String, usize)> {
    if chars.get(i) != Some(&'<') {
        return None;
    }
    // CommonMark's absolute-URI grammar excludes ASCII controls, U+0020 and
    // angle brackets, not Unicode whitespace or non-ASCII controls. Those
    // source characters belong to the complete URI; rejecting them can also
    // let an enclosing Markdown link steal an otherwise valid autolink.
    // Find the boundary before allocating, and account for unsuccessful scans
    // as well as accepted links. Renderer URL policies still apply separately.
    let mut j = i + 1;
    while let Some(&ch) = chars.get(j) {
        if matches!(ch, '>' | '<' | ' ') || ch.is_ascii_control() {
            break;
        }
        j += 1;
    }
    if !work.charge(j - i) || chars.get(j) != Some(&'>') || j == i + 1 {
        return None;
    }
    let content: String = chars[i + 1..j].iter().collect();
    if is_uri_autolink(&content) {
        // URI autolinks keep the destination verbatim (including `tel:`, `urn:`,
        // `mailto:`, and other opaque schemes that lack `://`).
        Some((content.clone(), content, j + 1))
    } else if is_email_autolink(&content) {
        let dest = format!("mailto:{content}");
        Some((content, dest, j + 1))
    } else {
        None
    }
}

/// A CommonMark absolute-URI autolink scheme: an ASCII letter followed by 1..=31
/// of `[A-Za-z0-9+.-]`, then a `:`. The body after the colon is validated by the
/// caller (no ASCII controls, U+0020, or angle brackets).
fn is_uri_autolink(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.first().is_none_or(|b| !b.is_ascii_alphabetic()) {
        return false;
    }
    let mut k = 1;
    while k < bytes.len() {
        let b = bytes[k];
        if b == b':' {
            // Scheme is `bytes[..k]`; total scheme length must be 2..=32.
            return (2..=32).contains(&k);
        }
        if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-') {
            k += 1;
        } else {
            return false;
        }
    }
    false
}

/// A CommonMark email autolink (the HTML5 email-address production).
fn is_email_autolink(s: &str) -> bool {
    let Some(at) = s.find('@') else {
        return false;
    };
    let (local, domain) = (&s[..at], &s[at + 1..]);
    if local.is_empty() || domain.is_empty() {
        return false;
    }
    let local_ok = local.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'.' | b'!'
                    | b'#'
                    | b'$'
                    | b'%'
                    | b'&'
                    | b'\''
                    | b'*'
                    | b'+'
                    | b'/'
                    | b'='
                    | b'?'
                    | b'^'
                    | b'_'
                    | b'`'
                    | b'{'
                    | b'|'
                    | b'}'
                    | b'~'
                    | b'-'
            )
    });
    if !local_ok {
        return false;
    }
    // Domain: dot-separated labels of `[A-Za-z0-9-]`, each 1..=63 chars and not
    // starting or ending with `-`.
    domain.split('.').all(|label| {
        let b = label.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && b[0] != b'-'
            && b[b.len() - 1] != b'-'
            && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'-')
    })
}

/// Longest possible body between `&` and `;` for a *valid* character reference.
/// CommonMark 0.31.2 bounds every form: the longest HTML5 named entity is
/// `CounterClockwiseContourIntegral` (31 chars), decimal numeric refs are at
/// most 7 digits (`&#` + 7), and hex at most 6 (`&#x` + 6). Anything longer can
/// never resolve, so we refuse to scan past this window. Capping the `;` search
/// keeps `&`-dense untrusted input linear instead of O(n^2) (each `&` otherwise
/// scanned to end-of-input) without changing the result for any valid input.
const MAX_CHAR_REF_BODY_LEN: usize = 32;

fn parse_character_reference(chars: &[char], i: usize) -> Option<(String, usize)> {
    if chars.get(i) != Some(&'&') {
        return None;
    }
    let slice = chars.get(i + 1..)?;
    let semi_offset = slice
        .iter()
        .take(MAX_CHAR_REF_BODY_LEN + 1)
        .position(|&ch| ch == ';')?;
    if semi_offset == 0 || semi_offset > MAX_CHAR_REF_BODY_LEN {
        return None;
    }
    let body_chars = &slice[..semi_offset];

    if body_chars == ['a', 'm', 'p'] {
        return Some(("&".to_string(), i + 1 + semi_offset + 1));
    }
    if body_chars == ['l', 't'] {
        return Some(("<".to_string(), i + 1 + semi_offset + 1));
    }
    if body_chars == ['g', 't'] {
        return Some((">".to_string(), i + 1 + semi_offset + 1));
    }
    if body_chars == ['q', 'u', 'o', 't'] {
        return Some(("\"".to_string(), i + 1 + semi_offset + 1));
    }
    if body_chars == ['a', 'p', 'o', 's'] {
        return Some(("'".to_string(), i + 1 + semi_offset + 1));
    }
    if body_chars == ['n', 'b', 's', 'p'] {
        return Some(("\u{a0}".to_string(), i + 1 + semi_offset + 1));
    }

    let mut buf = [0u8; MAX_CHAR_REF_BODY_LEN];
    for (idx, &ch) in body_chars.iter().enumerate() {
        if !ch.is_ascii() {
            return None;
        }
        buf[idx] = ch as u8;
    }
    let body_str = std::str::from_utf8(&buf[..body_chars.len()]).ok()?;

    let decoded: String = if let Some(numeric) = body_str
        .strip_prefix("#x")
        .or_else(|| body_str.strip_prefix("#X"))
    {
        decode_numeric_reference(numeric, 16)?.to_string()
    } else if let Some(numeric) = body_str.strip_prefix('#') {
        decode_numeric_reference(numeric, 10)?.to_string()
    } else {
        entities::lookup(body_str)?.to_string()
    };
    Some((decoded, i + 1 + semi_offset + 1))
}

fn parse_bare_url_autolink(
    chars: &[char],
    i: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, String, usize)> {
    if work.exhausted || !bare_url_left_boundary(chars, i) {
        return None;
    }

    let (is_www, domain_start) = match chars.get(i) {
        Some('h' | 'H') if starts_with_ascii_chars_ignore_case(chars, i, b"http://") => {
            (false, i + 7)
        }
        Some('h' | 'H') if starts_with_ascii_chars_ignore_case(chars, i, b"https://") => {
            (false, i + 8)
        }
        Some('w' | 'W') if starts_with_ascii_chars_ignore_case(chars, i, b"www.") => (true, i + 4),
        _ => return None,
    };

    let mut end = i;
    while end < chars.len() && !chars[end].is_whitespace() && chars[end] != '<' && chars[end] != '>'
    {
        end += 1;
    }
    // Include the forward scan and the suffix's parenthesis/trim passes. Failed
    // angle-autolink attempts must share the same bound as accepted candidates.
    if !work.charge(end.saturating_sub(i).saturating_mul(3).saturating_add(1)) {
        return None;
    }
    end = trim_bare_url_suffix(chars, i, end);
    if end <= domain_start || !bare_url_domain_is_valid(&chars[domain_start..end], work) {
        return None;
    }

    if bare_autolink_is_angle_attempt(chars, i, end, work)? {
        return None;
    }

    let label = chars[i..end].iter().collect::<String>();
    let dest = if is_www {
        format!("http://{label}")
    } else {
        label.clone()
    };
    Some((label, dest, end))
}

/// GFM excludes underscores from the final two domain segments, but allows
/// them in earlier subdomains and in the path/query/fragment. Keep the existing
/// short HTTP hosts and Unicode host text: this is an autolink grammar check,
/// not DNS validation. In particular, do not impose label lengths or reject
/// consecutive domain dots that the reference renderer accepts.
fn bare_url_domain_is_valid(chars: &[char], work: &mut InlineWorkBudget) -> bool {
    let mut scanned = 0;
    let mut has_host_text = false;
    let mut previous_has_underscore = false;
    let mut current_has_underscore = false;
    for &ch in chars {
        scanned += 1;
        match ch {
            // The prefix in www. is not host content. A path, port, or later
            // label cannot supply an empty or punctuation-only first label.
            '.' if !has_host_text => break,
            '.' => {
                previous_has_underscore = current_has_underscore;
                current_has_underscore = false;
            }
            '_' => current_has_underscore = true,
            '-' => {}
            ch if !ch.is_ascii_punctuation() && !ch.is_whitespace() && !ch.is_control() => {
                has_host_text = true;
            }
            _ => break,
        }
    }
    // Rejected domain scans are speculative work too: an underscore can admit
    // another URL candidate later in the same still-unconsumed source.
    work.charge(scanned.max(1))
        && has_host_text
        && !previous_has_underscore
        && !current_has_underscore
}

/// Parse a bare (scheme-less) email address into a `mailto:` autolink, GFM-style.
///
/// Returns `(label, dest, end)` where `label` is the matched address and `dest`
/// is `mailto:<label>`. Conservative: the local part is alphanumeric plus
/// `. - _ +`, the domain is dot-separated alphanumeric/`-`/`_` labels with at
/// least one dot, trailing sentence dots are trimmed, and the domain may not end
/// in `-`/`_` — so ordinary `@`-containing prose is not falsely linked.
fn parse_bare_email_autolink(
    chars: &[char],
    i: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, String, usize)> {
    if work.exhausted || !bare_email_left_boundary(chars, i) {
        return None;
    }
    let end = scan_bare_email_end(chars, i, work)?;
    if bare_autolink_is_angle_attempt(chars, i, end, work)? {
        return None;
    }

    let label: String = chars[i..end].iter().collect();
    let dest = format!("mailto:{label}");
    Some((label, dest, end))
}

/// GFM protocol autolinks keep the authored scheme in both the label and target.
/// XMPP additionally admits one slash-delimited resource made of ASCII letters,
/// digits, dots and at-signs. This is Markdown recognition, not a network action
/// or a change to any renderer's URL policy.
fn parse_bare_protocol_autolink(
    chars: &[char],
    i: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, String, usize)> {
    if work.exhausted || !bare_email_left_boundary(chars, i) {
        return None;
    }
    let (address_start, xmpp) = match chars.get(i) {
        Some('m' | 'M') if starts_with_ascii_chars_ignore_case(chars, i, b"mailto:") => {
            (i + 7, false)
        }
        Some('x' | 'X') if starts_with_ascii_chars_ignore_case(chars, i, b"xmpp:") => (i + 5, true),
        _ => return None,
    };
    if !work.charge(address_start - i) {
        return None;
    }
    let mut end = scan_bare_email_end(chars, address_start, work)?;
    if xmpp && chars.get(end) == Some(&'/') {
        let resource_start = end + 1;
        let mut next = resource_start;
        while chars
            .get(next)
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '@'))
        {
            next += 1;
        }
        // Include unsuccessful resource scans and the trailing-dot pass in the
        // same speculative budget as the address, before exposing a link.
        if !work.charge(next.saturating_sub(end).saturating_mul(2)) {
            return None;
        }
        while next > resource_start && chars[next - 1] == '.' {
            next -= 1;
        }
        if next > resource_start {
            end = next;
        }
    }
    if bare_autolink_is_angle_attempt(chars, i, end, work)? {
        return None;
    }
    let label: String = chars[i..end].iter().collect();
    Some((label.clone(), label, end))
}

/// Shared address grammar for bare email, mailto and XMPP. The caller owns the
/// left boundary and any scheme/resource; every accepted or rejected scan is
/// charged here before returning its end index.
fn scan_bare_email_end(chars: &[char], i: usize, work: &mut InlineWorkBudget) -> Option<usize> {
    let mut j = i;
    while chars
        .get(j)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        j += 1;
    }
    // A rejected local part can be retried after every underscore. Charge it
    // before any early return, even when the paragraph's only '@' is elsewhere.
    if !work.charge(j.saturating_sub(i).saturating_add(1)) {
        return None;
    }
    // Need a non-empty local part immediately followed by `@`.
    if j == i || chars.get(j) != Some(&'@') {
        return None;
    }
    j += 1;
    let domain_start = j;
    if chars.get(j) == Some(&'.') {
        return None;
    }
    while chars
        .get(j)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        // A double dot cannot join email-domain segments. Stop at the first
        // dot so a valid preceding address remains linkable and the entire
        // punctuation suffix stays ordinary source, as in the GFM extension.
        if chars[j] == '.' && chars.get(j + 1) == Some(&'.') {
            break;
        }
        j += 1;
    }
    // Cover the domain scan, trailing-dot trim and dotted-domain validation.
    if !work.charge(
        j.saturating_sub(domain_start)
            .saturating_mul(3)
            .saturating_add(1),
    ) {
        return None;
    }
    // Trim trailing dots (sentence punctuation), then require a real dotted domain
    // that does not end in `-`/`_`.
    let mut end = j;
    while end > domain_start && chars[end - 1] == '.' {
        end -= 1;
    }
    if end <= domain_start || matches!(chars[end - 1], '-' | '_') {
        return None;
    }
    if !chars[domain_start..end].contains(&'.') {
        return None;
    }

    Some(end)
}

/// Unescaped `< ... >` belongs to the angle-autolink grammar, even when that
/// grammar rejects its whitespace. Keep the URL and email rules identical and
/// account for whitespace/escape lookaround in the shared speculative budget.
fn bare_autolink_is_angle_attempt(
    chars: &[char],
    start: usize,
    end: usize,
    work: &mut InlineWorkBudget,
) -> Option<bool> {
    let mut prev_non_ws = start;
    while prev_non_ws > 0 && chars[prev_non_ws - 1].is_whitespace() {
        prev_non_ws -= 1;
    }
    if !work.charge(start.saturating_sub(prev_non_ws).saturating_add(1)) {
        return None;
    }
    if prev_non_ws > 0
        && chars[prev_non_ws - 1] == '<'
        && !is_char_escaped(chars, prev_non_ws - 1, work)?
    {
        let mut next_non_ws = end;
        while next_non_ws < chars.len() && chars[next_non_ws].is_whitespace() {
            next_non_ws += 1;
        }
        if !work.charge(next_non_ws.saturating_sub(end).saturating_add(1)) {
            return None;
        }
        if next_non_ws < chars.len()
            && chars[next_non_ws] == '>'
            && !is_char_escaped(chars, next_non_ws, work)?
        {
            return Some(true);
        }
    }
    Some(false)
}

#[inline(always)]
fn starts_with_ascii_chars_ignore_case(chars: &[char], i: usize, needle: &[u8]) -> bool {
    let Some(end) = i.checked_add(needle.len()) else {
        return false;
    };
    let Some(window) = chars.get(i..end) else {
        return false;
    };
    for idx in 0..needle.len() {
        let got = window[idx];
        if !got.is_ascii() || !(got as u8).eq_ignore_ascii_case(&needle[idx]) {
            return false;
        }
    }
    true
}

fn is_char_escaped(chars: &[char], idx: usize, work: &mut InlineWorkBudget) -> Option<bool> {
    let mut bs = 0;
    let mut p = idx;
    while p > 0 && chars[p - 1] == '\\' {
        bs += 1;
        p -= 1;
    }
    work.charge(bs + 1).then_some(bs % 2 == 1)
}

fn bare_url_left_boundary(chars: &[char], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    chars.get(i - 1).is_some_and(|ch| {
        ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | '"' | '\'' | '*' | '_' | '~')
    })
}

// Address lists commonly omit the space after their separator. Only the
// following address owns a link; its separator remains ordinary source.
fn bare_email_left_boundary(chars: &[char], i: usize) -> bool {
    bare_url_left_boundary(chars, i) || (i > 0 && matches!(chars[i - 1], ',' | ';'))
}

const fn bare_url_trailing_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '.' | ',' | ':' | '!' | '?' | '*' | '_' | '~' | '\'' | '"'
    )
}

/// GFM autolinks preserve punctuation in the interior, including Markdown
/// delimiters, while excluding sentence/formatting suffixes, unmatched ')' and
/// terminal entity-shaped `&name;` text. An entity suffix returns to the prose
/// tokenizer, so real entities decode and unknown names retain their spelling.
/// Count parentheses at most once and scan each suffix only once: alternating
/// punctuation/entity suffixes must not repeatedly scan the complete URL.
fn trim_bare_url_suffix(chars: &[char], start: usize, mut end: usize) -> usize {
    let mut excess_closes = None;
    while end > start {
        if bare_url_trailing_punctuation(chars[end - 1]) {
            end -= 1;
        } else if chars[end - 1] == ';' {
            let name_end = end - 1;
            let mut name_start = name_end;
            while name_start > start && chars[name_start - 1].is_ascii_alphanumeric() {
                name_start -= 1;
            }
            end = if name_start < name_end && name_start > start && chars[name_start - 1] == '&' {
                name_start - 1
            } else {
                name_end
            };
        } else if chars[end - 1] == ')' {
            let excess = excess_closes.get_or_insert_with(|| {
                let (opens, closes) =
                    chars[start..end]
                        .iter()
                        .fold((0usize, 0usize), |counts, ch| match ch {
                            '(' => (counts.0 + 1, counts.1),
                            ')' => (counts.0, counts.1 + 1),
                            _ => counts,
                        });
                closes.saturating_sub(opens)
            });
            if *excess == 0 {
                break;
            }
            end -= 1;
            *excess -= 1;
        } else {
            break;
        }
    }
    end
}

fn decode_numeric_reference(value: &str, radix: u32) -> Option<char> {
    if value.is_empty() {
        return None;
    }
    if radix == 10 && value.len() > 7 {
        return None;
    }
    if radix == 16 && value.len() > 6 {
        return None;
    }
    // Only an all-digits run (in the given radix) is a numeric reference at all;
    // verify bytes directly without UTF-8 char iterator overhead.
    for &b in value.as_bytes() {
        if !(b as char).is_digit(radix) {
            return None;
        }
    }
    // CommonMark: the NUL code point (U+0000), out-of-range values (> U+10FFFF,
    // including digit runs that overflow `u32`), and surrogate code points
    // (U+D800..=U+DFFF) all decode to the replacement character U+FFFD rather
    // than emitting a raw/invalid byte. `char::from_u32` already rejects
    // surrogates and out-of-range scalars; we additionally fold U+0000 so a
    // literal NUL never reaches the output.
    let code = u32::from_str_radix(value, radix).unwrap_or(u32::MAX);
    Some(
        char::from_u32(code)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}'),
    )
}

fn is_html_tag_name_start(c: char) -> bool {
    c.is_ascii_alphabetic()
}

fn is_html_tag_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

fn is_html_attr_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':'
}

fn is_html_attr_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

fn is_html_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

fn parse_inline_html(
    chars: &[char],
    i: usize,
    work: &mut InlineWorkBudget,
) -> Option<(String, usize)> {
    if work.exhausted {
        return None;
    }
    let result = scan_inline_html_end(chars, i);
    let scanned = match result {
        Ok(end) | Err(end) => end.saturating_sub(i),
    };
    // Attribute whitespace can be inspected twice when '=' is absent.
    if !work.charge(scanned.saturating_mul(2)) {
        return None;
    }
    let next = result.ok()?;
    Some((chars[i..next].iter().collect(), next))
}

/// Return the end of a tag, or the furthest inspected offset on failure.
/// Returning the cursor even for malformed tags lets the caller bound repeated
/// scans without imposing a fixed length cap on valid HTML attributes.
fn scan_inline_html_end(chars: &[char], i: usize) -> Result<usize, usize> {
    if chars.get(i) != Some(&'<') {
        return Err(i);
    }
    let n = chars.len();
    // 1. Comment: the short <!--> and <!---> forms, or <!-- ... -->.
    if chars.get(i + 1) == Some(&'!')
        && chars.get(i + 2) == Some(&'-')
        && chars.get(i + 3) == Some(&'-')
    {
        // These complete comments must stop before any following Markdown.
        // Searching only for a later '-->' would give that text (and any
        // links inside it) to the comment instead of the inline parser.
        if chars.get(i + 4) == Some(&'>') {
            return Ok(i + 5);
        }
        if chars.get(i + 4) == Some(&'-') && chars.get(i + 5) == Some(&'>') {
            return Ok(i + 6);
        }
        let mut j = i + 4;
        while j + 2 < n {
            if chars[j] == '-' && chars[j + 1] == '-' && chars[j + 2] == '>' {
                return Ok(j + 3);
            }
            j += 1;
        }
        return Err(j);
    }
    // 2. Processing instruction: <? ... ?>
    if chars.get(i + 1) == Some(&'?') {
        let mut j = i + 2;
        while j + 1 < n {
            if chars[j] == '?' && chars[j + 1] == '>' {
                return Ok(j + 2);
            }
            j += 1;
        }
        return Err(j);
    }
    // 3. CDATA: <![CDATA[ ... ]]>
    if i + 8 < n && chars[i + 1..i + 9].iter().collect::<String>() == "![CDATA[" {
        let mut j = i + 9;
        while j + 2 < n {
            if chars[j] == ']' && chars[j + 1] == ']' && chars[j + 2] == '>' {
                return Ok(j + 3);
            }
            j += 1;
        }
        return Err(j);
    }
    // 4. Declaration: <!ASCII_LETTER ... > (CommonMark 0.31.2). The
    // contents are opaque even when the first letter is lowercase; otherwise
    // link-looking text inside a declaration can steal its enclosing link.
    if chars.get(i + 1) == Some(&'!') && chars.get(i + 2).is_some_and(|c| c.is_ascii_alphabetic()) {
        let mut j = i + 3;
        while j < n && chars[j] != '>' {
            j += 1;
        }
        if j < n && chars[j] == '>' {
            return Ok(j + 1);
        }
        return Err(j);
    }
    // 5. Closing tag: </tag_name whitespace* >
    if chars.get(i + 1) == Some(&'/') {
        let mut j = i + 2;
        if j >= n || !is_html_tag_name_start(chars[j]) {
            return Err(j);
        }
        while j < n && is_html_tag_name_char(chars[j]) {
            j += 1;
        }
        while j < n && is_html_whitespace(chars[j]) {
            j += 1;
        }
        if j < n && chars[j] == '>' {
            return Ok(j + 1);
        }
        return Err(j);
    }
    // 6. Open tag: <tag_name (whitespace+ attr)* whitespace* /? >
    let mut j = i + 1;
    if j >= n || !is_html_tag_name_start(chars[j]) {
        return Err(j);
    }
    while j < n && is_html_tag_name_char(chars[j]) {
        j += 1;
    }
    loop {
        let ws_start = j;
        while j < n && is_html_whitespace(chars[j]) {
            j += 1;
        }
        let had_ws = j > ws_start;
        if j < n && chars[j] == '/' {
            j += 1;
            // Whitespace may precede '/>', but cannot split the token. An
            // invalid tag remains Markdown, including apparent attributes.
            if j < n && chars[j] == '>' {
                return Ok(j + 1);
            }
            return Err(j);
        }
        if j < n && chars[j] == '>' {
            return Ok(j + 1);
        }
        if !had_ws || j >= n || !is_html_attr_name_start(chars[j]) {
            return Err(j);
        }
        while j < n && is_html_attr_name_char(chars[j]) {
            j += 1;
        }
        let before_eq = j;
        while j < n && is_html_whitespace(chars[j]) {
            j += 1;
        }
        if j < n && chars[j] == '=' {
            j += 1;
            while j < n && is_html_whitespace(chars[j]) {
                j += 1;
            }
            if j >= n {
                return Err(j);
            }
            if chars[j] == '"' {
                j += 1;
                while j < n && chars[j] != '"' {
                    j += 1;
                }
                if j >= n || chars[j] != '"' {
                    return Err(j);
                }
                j += 1;
            } else if chars[j] == '\'' {
                j += 1;
                while j < n && chars[j] != '\'' {
                    j += 1;
                }
                if j >= n || chars[j] != '\'' {
                    return Err(j);
                }
                j += 1;
            } else {
                let val_start = j;
                while j < n
                    && !is_html_whitespace(chars[j])
                    && !matches!(chars[j], '"' | '\'' | '=' | '<' | '>' | '`')
                {
                    j += 1;
                }
                if j == val_start {
                    return Err(j);
                }
            }
        } else {
            j = before_eq;
        }
    }
}

fn find_closing_bracket(chars: &[char], open: usize) -> Option<usize> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let mut depth = 1;
    let mut i = open + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Pair source brackets within a link label, where GFM bare autolinks are
/// disabled. Opaque inline atoms and accepted link targets own their source. The
/// stack walks the label once; speculative recognizers share the inline work
/// budget, including failed scans. A lookup is O(1).
///
/// The table is 4 bytes per char (`u32` + sentinel) instead of the 16 of
/// `Option<usize>` whenever the slice fits `u32` indices — every reachable
/// input (the CLI caps files at 64 MiB; wasm32 cannot address a slice past
/// `u32::MAX`), while unbounded library callers beyond that keep the
/// full-width entries (pass-5 discipline: guard the domain, keep a full-width
/// fallback). The pairing loop lives once in
/// [`compute_bracket_pairs_in`](compute_bracket_pairs_in) and both
/// representations monomorphize from that single source, so pairing decisions
/// are identical by construction.
#[derive(Debug)]
enum BracketPairs {
    /// `u32::MAX` marks an unpaired `[`; routing guarantees every recorded
    /// close index is `< chars.len() <= u32::MAX`, so the sentinel cannot
    /// collide with a real index.
    Compact(Vec<u32>),
    /// Fallback for slices longer than `u32::MAX` chars (16 bytes per char,
    /// exactly the pre-pass-25 representation).
    Wide(Vec<Option<usize>>),
}

/// Sentinel stored in the compact table for a `[` with no closing `]`.
const UNPAIRED_BRACKET: u32 = u32::MAX;

impl BracketPairs {
    /// The `]` index closing the `[` at `open`, if any — value-for-value the
    /// entry the old `Vec<Option<usize>>` held at `open` (out-of-bounds and
    /// unpaired both map to `None`).
    fn partner(&self, open: usize) -> Option<usize> {
        match self {
            BracketPairs::Compact(table) => match table.get(open) {
                None | Some(&UNPAIRED_BRACKET) => None,
                Some(&close) => Some(close as usize),
            },
            BracketPairs::Wide(table) => table.get(open).copied().flatten(),
        }
    }
}

/// Storage half of the pairing pass: how each representation starts all-unpaired,
/// records one pair, and reads one back. Pairing decisions stay in the shared
/// generic loop, including the allocation-free single-candidate representation.
trait PairTable {
    fn unpaired(len: usize) -> Self;
    fn record(&mut self, open: usize, close: usize, contains_link: bool);
    #[cfg(test)]
    fn partner(&self, open: usize) -> Option<usize>;
}

/// 4 bytes per char; domain `len <= u32::MAX` (enforced by
/// [`compute_bracket_pairs`], so `record`'s narrowing cast is lossless).
struct CompactTable(Vec<u32>);

/// 16 bytes per char; works for any `len`.
struct WideTable(Vec<Option<usize>>);

impl PairTable for CompactTable {
    fn unpaired(len: usize) -> Self {
        CompactTable(vec![UNPAIRED_BRACKET; len])
    }
    fn record(&mut self, open: usize, close: usize, _contains_link: bool) {
        // Lossless: close < len <= u32::MAX on this arm.
        self.0[open] = close as u32;
    }
    #[cfg(test)]
    fn partner(&self, open: usize) -> Option<usize> {
        match self.0.get(open) {
            None | Some(&UNPAIRED_BRACKET) => None,
            Some(&close) => Some(close as usize),
        }
    }
}

impl PairTable for WideTable {
    fn unpaired(len: usize) -> Self {
        WideTable(vec![None; len])
    }
    fn record(&mut self, open: usize, close: usize, _contains_link: bool) {
        self.0[open] = Some(close);
    }
    #[cfg(test)]
    fn partner(&self, open: usize) -> Option<usize> {
        self.0.get(open).copied().flatten()
    }
}

/// A prose probe needs only its root pair. Nested pairs are overwritten, and
/// the scanner stops as soon as it records the requested root's closing bracket.
struct SinglePair(Option<(usize, usize, bool)>);

impl PairTable for SinglePair {
    fn unpaired(_len: usize) -> Self {
        SinglePair(None)
    }
    fn record(&mut self, open: usize, close: usize, contains_link: bool) {
        self.0 = Some((open, close, contains_link));
    }
    #[cfg(test)]
    fn partner(&self, open: usize) -> Option<usize> {
        self.0
            .filter(|&(index, _, _)| index == open)
            .map(|(_, close, _)| close)
    }
}

/// Start at the actual prose tokenizer's candidate, never at punctuation in a
/// consumed URL. Successful neighboring links scan disjoint labels. Repeated
/// scans share the work budget. A probe reaching EOF also proves which nested
/// openers have no close. Consume those positions in tokenizer order so a run
/// of literal brackets cannot erase unrelated formatting through work exhaustion.
fn find_link_label_close(
    chars: &[char],
    start: usize,
    open: usize,
    refs: &ReferenceMap,
    work: &mut InlineWorkBudget,
    unmatched: &mut Vec<usize>,
) -> Option<usize> {
    while unmatched.last().is_some_and(|&index| index < open) {
        unmatched.pop();
    }
    if unmatched.last() == Some(&open) {
        // A failed image can probe the same bracket again as an ordinary link.
        return None;
    }
    compute_bracket_pairs_in::<SinglePair>(chars, refs, work, start, Some(open), Some(unmatched))
        .0
        .filter(|&(index, _, _)| index == open)
        .map(|(_, close, _)| close)
}

/// Determine whether an otherwise valid citation has a real Markdown target.
/// Use the same opaque-atom and nested-link grammar as ordinary parsing. If no
/// target survives, the citation keeps its original bounded, literal ID, even
/// when that ID contains punctuation resembling code or HTML.
///
/// This lookahead can encounter another caret opener after an opaque atom has
/// crossed the apparent note boundary. Share both depth and work limits with
/// the tokenizer so speculative ownership never creates unbounded recursion.
fn link_before_footnote(
    chars: &[char],
    open: usize,
    refs: &ReferenceMap,
    work: &mut InlineWorkBudget,
) -> Option<(usize, usize)> {
    if work.depth >= MAX_INLINE_PARSE_RECURSION {
        work.exhaust(InlineLimit::Depth);
        return None;
    }
    work.depth += 1;
    let pair = compute_bracket_pairs_in::<SinglePair>(chars, refs, work, open, Some(open), None).0;
    work.depth -= 1;
    let (_, close, contains_link) = pair.filter(|&(index, _, _)| index == open)?;
    if contains_link {
        return None;
    }
    let next = parse_inline_link_target(chars, close, work)
        .map(|target| target.next)
        .or_else(|| reference_link_target(chars, open, close, refs, work).map(|(_, next)| next))?;
    Some((close, next))
}

struct OpenBracket {
    index: usize,
    image: bool,
    contains_link: bool,
    contains_bracket_link: bool,
}

/// `S` chooses only the table storage width. Matching recognizes the same
/// opaque atoms and target grammar as the tokenizer. Accepted inner links make
/// an outer link invalid. Images flatten visible child links, but accepted
/// bracket links still deactivate earlier link openers across that image.
fn compute_bracket_pairs_in<S: PairTable>(
    chars: &[char],
    refs: &ReferenceMap,
    work: &mut InlineWorkBudget,
    start: usize,
    root: Option<usize>,
    unmatched: Option<&mut Vec<usize>>,
) -> S {
    let mut pairs = S::unpaired(chars.len());
    let capacity = if root.is_some() { 4 } else { chars.len() / 64 };
    let mut open_stack: Vec<OpenBracket> = Vec::with_capacity(capacity);
    let mut code_runs = CodeSpanSearch::default();
    let mut i = start;
    while i < chars.len() && work.charge(1) {
        match chars[i] {
            '\\' => i += 1,
            '`' => {
                let Some(n) = run_len(chars, i, '`', work) else {
                    break;
                };
                if let Some(end) = code_runs.find_close(chars, i + n, n, work) {
                    i = end + n - 1;
                } else {
                    i += n - 1;
                }
            }
            '$' => {
                let Some(n) = run_len(chars, i, '$', work) else {
                    break;
                };
                if let Some((_, next)) =
                    parse_math_delim(chars, i, if n >= 2 { 2 } else { 1 }, work)
                {
                    i = next - 1;
                }
            }
            '<' => {
                if let Some((_, _, next)) = parse_autolink(chars, i, work) {
                    if let Some(parent) = open_stack.last_mut() {
                        parent.contains_link = true;
                    }
                    i = next - 1;
                } else if let Some((_, next)) = parse_inline_html(chars, i, work) {
                    i = next - 1;
                }
            }
            '!' if chars.get(i + 1) == Some(&'[') => {
                // This branch, rather than inspecting the preceding character
                // at '[', distinguishes a real image from an escaped literal '!'.
                i += 1;
                open_stack.push(OpenBracket {
                    index: i,
                    image: true,
                    contains_link: false,
                    contains_bracket_link: false,
                });
            }
            '[' => {
                if root != Some(i)
                    && chars.get(i + 1) == Some(&'^')
                    && let Some((_, note_next)) = parse_footnote_ref_id(chars, i + 2)
                {
                    if let Some((close, next)) = link_before_footnote(chars, i, refs, work) {
                        pairs.record(i, close, false);
                        if let Some(parent) = open_stack.last_mut() {
                            parent.contains_link = true;
                            parent.contains_bracket_link = true;
                        }
                        i = next - 1;
                    } else {
                        // An actual citation is opaque. Its punctuation must
                        // not steal the enclosing link's closing bracket.
                        i = note_next - 1;
                    }
                } else {
                    open_stack.push(OpenBracket {
                        index: i,
                        image: false,
                        contains_link: false,
                        contains_bracket_link: false,
                    });
                }
            }
            ']' => {
                if let Some(open) = open_stack.pop() {
                    let blocks_link = open.contains_link || open.contains_bracket_link;
                    pairs.record(open.index, i, blocks_link);
                    if root == Some(open.index) {
                        break;
                    }
                    let next = if open.image || !blocks_link {
                        parse_inline_link_target(chars, i, work)
                            .map(|target| target.next)
                            .or_else(|| {
                                reference_link_target(chars, open.index, i, refs, work)
                                    .map(|(_, next)| next)
                            })
                    } else {
                        None
                    };
                    let contains_link = if next.is_some() {
                        !open.image
                    } else {
                        open.contains_link
                    };
                    let contains_bracket_link =
                        open.contains_bracket_link || (next.is_some() && !open.image);
                    if let Some(parent) = open_stack.last_mut() {
                        parent.contains_link |= contains_link;
                        parent.contains_bracket_link |= contains_bracket_link;
                    }
                    if let Some(next) = next {
                        i = next - 1;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if i >= chars.len()
        && !work.exhausted
        && let Some(unmatched) = unmatched
    {
        // Only record openers the label grammar actually visited. In particular,
        // an intervening opaque atom may have hidden other source brackets.
        unmatched.clear();
        unmatched.extend(open_stack.into_iter().rev().map(|open| open.index));
    }
    pairs
}

fn compute_bracket_pairs(
    chars: &[char],
    refs: &ReferenceMap,
    work: &mut InlineWorkBudget,
) -> BracketPairs {
    // Indices are < len, so len <= u32::MAX keeps every recorded index at
    // u32::MAX - 1 or below — the sentinel stays collision-free even at the
    // boundary. On wasm32 (usize == u32) the comparison is tautologically true
    // and Compact is the only live arm.
    if chars.len() <= u32::MAX as usize {
        BracketPairs::Compact(
            compute_bracket_pairs_in::<CompactTable>(chars, refs, work, 0, None, None).0,
        )
    } else {
        BracketPairs::Wide(
            compute_bracket_pairs_in::<WideTable>(chars, refs, work, 0, None, None).0,
        )
    }
}

// CommonMark reference identity collapses only spaces, tabs and line endings.
// Other Unicode whitespace remains significant, including in an otherwise
// whitespace-only label. Definitions, uses and editor source spans share this.
fn is_reference_label_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n')
}

fn normalize_reference_label_chars(label: &[char]) -> Option<String> {
    // Definitions and uses share the source-character limit, before trimming
    // whitespace or case folding. Invalid definitions must stay visible.
    if label.len() > MAX_REFERENCE_LABEL_LEN {
        return None;
    }
    let mut escaped = false;
    for &ch in label {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '[' || ch == ']' {
            return None;
        }
    }
    let mut start = 0usize;
    while start < label.len() && is_reference_label_whitespace(label[start]) {
        start += 1;
    }
    let mut end = label.len();
    while end > start && is_reference_label_whitespace(label[end - 1]) {
        end -= 1;
    }

    let mut out = String::with_capacity(end.saturating_sub(start));
    let mut pending_space = false;
    for &ch in &label[start..end] {
        if is_reference_label_whitespace(ch) {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        unicode_casefold::push(ch, &mut out);
        pending_space = false;
    }
    if out.is_empty() { None } else { Some(out) }
}

fn skip_spaces(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i] == ' ' || chars[*i] == '\t') {
        *i += 1;
    }
}

fn inlines_to_plain(inlines: &[Inline]) -> String {
    let mut s = String::new();
    push_inlines_to_plain(inlines, &mut s);
    s
}

fn push_inlines_to_plain(inlines: &[Inline], out: &mut String) {
    for inl in inlines {
        match inl {
            Inline::Text(t) | Inline::Code(t) | Inline::Math(t) | Inline::DisplayMath(t) => {
                out.push_str(t)
            }
            Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strikethrough(c) => {
                push_inlines_to_plain(c, out);
            }
            Inline::Link { content, .. } => push_inlines_to_plain(content, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::FootnoteRef { id } => out.push_str(&format!("[^{id}]")),
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
            // Raw tags and comments are not image-description text. Visible
            // text between tags has its own inline node; escaped markup and
            // code spans remain literal through the Text/Code arms above.
            Inline::Html(_) => {}
        }
    }
}

// ---- small helpers ----------------------------------------------------------

/// Width, in columns, of a line's leading indentation. Tabs advance to the next
/// 4-column tab stop (CommonMark), so a single leading tab counts as the four
/// columns that make a line indented code. Only the leading run is measured;
/// tabs elsewhere on the line are left for the content to keep verbatim.
fn leading_spaces(line: &str) -> usize {
    let mut col = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => col += 1,
            '\t' => col += 4 - col % 4,
            _ => break,
        }
    }
    col
}

/// Strip up to `n` columns of leading indentation from a fenced code block's
/// content line, matching the opening fence's indent (CommonMark). Spaces are
/// one column each; a leading tab (advancing to the next 4-column stop) is only
/// removed whole, so it is left intact when fewer columns than it spans remain
/// to strip — a partial tab is never split.
fn strip_fence_indent(line: &str, n: usize) -> &str {
    if n == 0 {
        return line;
    }
    let mut col = 0usize;
    let mut byte = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' if col < n => {
                col += 1;
                byte += 1;
            }
            '\t' if col + (4 - col % 4) <= n => {
                col += 4 - col % 4;
                byte += 1;
            }
            _ => break,
        }
    }
    &line[byte..]
}

#[inline(always)]
fn trim_space_tab(s: &str) -> &str {
    trim_start_space_tab(trim_end_space_tab(s))
}

/// CommonMark blank line: only U+0020 and U+0009. Unicode `trim()` also strips
/// NBSP/Zs and would drop a line that is only `\u{00A0}`.
#[inline(always)]
fn is_blank_line(line: &str) -> bool {
    trim_space_tab(line).is_empty()
}

/// Byte-scan form of `s.trim_start_matches(is_space_or_tab)`: `' '` and `'\t'`
/// are single-byte chars and no multi-byte UTF-8 sequence can contain either
/// byte (continuation/lead bytes are >= 0x80), so skipping exactly those bytes
/// from the front lands on the same char boundary the char-pattern trim does —
/// without decoding each char.
#[inline(always)]
fn trim_start_space_tab(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && is_space_or_tab_byte(bytes[i]) {
        i += 1;
    }
    debug_assert!(s.is_char_boundary(i));
    &s[i..]
}

/// Byte-scan form of `s.trim_end_matches(is_space_or_tab)`; same equivalence
/// argument as [`trim_start_space_tab`], mirrored: the first non-space/tab byte
/// met from the right can only be the last byte of a char the char-pattern trim
/// would also stop at, so `end` stays a char boundary.
#[inline(always)]
fn trim_end_space_tab(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 && is_space_or_tab_byte(bytes[end - 1]) {
        end -= 1;
    }
    debug_assert!(s.is_char_boundary(end));
    &s[..end]
}

/// ASCII bytes that are Unicode whitespace (White_Space): U+0009..U+000D and
/// U+0020. This is the whole ASCII part of `char::is_whitespace`.
const UNICODE_WS_ASCII_TABLE: [bool; 256] = {
    let mut table = [false; 256];
    table[0x09] = true;
    table[0x0A] = true;
    table[0x0B] = true;
    table[0x0C] = true;
    table[0x0D] = true;
    table[0x20] = true;
    table
};

#[inline(always)]
const fn is_unicode_ws_ascii(byte: u8) -> bool {
    UNICODE_WS_ASCII_TABLE[byte as usize]
}

/// If a multi-byte Unicode-whitespace char starts at `i`, return its byte
/// length. The complete non-ASCII White_Space set, as UTF-8 bytes:
/// U+0085 (C2 85), U+00A0 (C2 A0), U+1680 (E1 9A 80), U+2000..U+200A
/// (E2 80 80..8A), U+2028/U+2029 (E2 80 A8/A9), U+202F (E2 80 AF),
/// U+205F (E2 81 9F), U+3000 (E3 80 80). Each sequence is the unique UTF-8
/// encoding of its codepoint, and no other codepoint encodes to these bytes,
/// so matching bytes decides whitespace exactly like `char::is_whitespace`
/// without decoding. (U+200B and U+FEFF are NOT White_Space — deliberately
/// absent, and pinned by tests.)
#[inline(always)]
fn multibyte_unicode_ws_len(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes.get(i) {
        Some(0xC2) => match bytes.get(i + 1) {
            Some(0x85) | Some(0xA0) => Some(2),
            _ => None,
        },
        Some(0xE1) => {
            if bytes.get(i + 1) == Some(&0x9A) && bytes.get(i + 2) == Some(&0x80) {
                Some(3)
            } else {
                None
            }
        }
        Some(0xE2) => match bytes.get(i + 1) {
            Some(&0x80) => match bytes.get(i + 2) {
                Some(0x80..=0x8A) | Some(0xA8) | Some(0xA9) | Some(0xAF) => Some(3),
                _ => None,
            },
            Some(&0x81) if bytes.get(i + 2) == Some(&0x9F) => Some(3),
            _ => None,
        },
        Some(0xE3) => {
            if bytes.get(i + 1) == Some(&0x80) && bytes.get(i + 2) == Some(&0x80) {
                Some(3)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Byte-level `str::trim_start()`: skip Unicode whitespace from the front
/// without decoding chars. Exactly equivalent to
/// `s.trim_start_matches(char::is_whitespace)` on every valid UTF-8 input:
/// ASCII whitespace bytes are matched by table, and a lead byte is matched only
/// when the full multi-byte sequence is one of the 19 non-ASCII whitespace
/// chars; every other char stops the scan at the boundary it starts on.
fn trim_start_unicode_ws(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte < 0x80 {
            if !is_unicode_ws_ascii(byte) {
                break;
            }
            i += 1;
        } else {
            match multibyte_unicode_ws_len(bytes, i) {
                Some(len) => i += len,
                None => break,
            }
        }
    }
    debug_assert!(s.is_char_boundary(i));
    &s[i..]
}

/// Byte-level `str::trim_end()`: skip Unicode whitespace from the back. ASCII
/// whitespace bytes are single-byte chars; the first byte >= 0x80 met from the
/// right is the last byte of a multi-byte char, whose start is found by walking
/// back over continuation bytes (0b10xxxxxx) — the whole char is then removed
/// only if it is one of the 19 non-ASCII whitespace chars. Equivalence to
/// `s.trim_end_matches(char::is_whitespace)` is pinned exhaustively by tests.
fn trim_end_unicode_ws(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 {
        let byte = bytes[end - 1];
        if byte < 0x80 {
            if !is_unicode_ws_ascii(byte) {
                break;
            }
            end -= 1;
            continue;
        }
        let mut start = end - 1;
        while start > 0 && (bytes[start] & 0xC0) == 0x80 {
            start -= 1;
        }
        if multibyte_unicode_ws_len(bytes, start) == Some(end - start) {
            end = start;
        } else {
            break;
        }
    }
    debug_assert!(s.is_char_boundary(end));
    &s[..end]
}

/// Byte-level `str::trim()`: exactly `s.trim_matches(char::is_whitespace)`.
/// Ordering of the start/end scans is immaterial — both bound the same
/// first/last non-whitespace chars — matching std's `trim_matches` result.
fn trim_unicode_ws(s: &str) -> &str {
    trim_start_unicode_ws(trim_end_unicode_ws(s))
}

fn starts_space_or_tab(s: &str) -> bool {
    s.as_bytes()
        .first()
        .is_some_and(|&byte| is_space_or_tab_byte(byte))
}

fn is_space_or_tab(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

fn is_space_or_tab_byte(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// Remove up to `n` columns of leading indentation, expanding tabs to 4-column
/// tab stops. A tab that would straddle the `n`-column boundary is left intact
/// (we never split a tab into spaces, so the result stays a borrowed slice).
fn strip_n(line: &str, n: usize) -> &str {
    let mut col = 0usize;
    for (idx, ch) in line.char_indices() {
        if col >= n {
            return &line[idx..];
        }
        match ch {
            ' ' => col += 1,
            '\t' => {
                let next = col + (4 - col % 4);
                if next > n {
                    return &line[idx..];
                }
                col = next;
            }
            _ => return &line[idx..],
        }
    }
    ""
}

fn is_ascii_punct(c: char) -> bool {
    c.is_ascii_punctuation()
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod inline_autolink_candidate_tests {
    use super::{
        INLINE_PARSE_WORK_MULTIPLIER, InlineWorkBudget, inline_char_maybe_bare_email_start,
        inline_chars_maybe_bare_url_start, parse_bare_email_autolink, parse_bare_url_autolink,
    };

    fn work(remaining: usize) -> InlineWorkBudget {
        InlineWorkBudget {
            remaining,
            ..InlineWorkBudget::default()
        }
    }

    fn maybe_bare_url_start(text: &str, idx: usize) -> bool {
        let chars = text.chars().collect::<Vec<_>>();
        inline_chars_maybe_bare_url_start(&chars, idx)
    }

    #[test]
    fn bare_autolink_candidate_gate_matches_supported_bare_forms() {
        assert!(maybe_bare_url_start("See http://example.test", 4));
        assert!(maybe_bare_url_start("See https://example.test", 4));
        assert!(maybe_bare_url_start("See www.example.test", 4));
        assert!(maybe_bare_url_start("See HTTP://example.test", 4));
        assert!(maybe_bare_url_start("See HTTPS://example.test", 4));
        assert!(maybe_bare_url_start("See WWW.example.test", 4));
        assert!(!maybe_bare_url_start("ship shape and whole words", 1));
        assert!(!maybe_bare_url_start("Email user@example.test", 0));

        for ch in ['a', 'Z', '0', '.', '-', '_', '+'] {
            assert!(inline_char_maybe_bare_email_start(ch));
        }
        for ch in ['@', '*', '`', ' '] {
            assert!(!inline_char_maybe_bare_email_start(ch));
        }
    }

    #[test]
    fn bare_autolink_is_case_insensitive_for_http_https_www() {
        use super::parse_inlines;
        use crate::ast::Inline;

        fn links(src: &str) -> Vec<(String, String)> {
            parse_inlines(src)
                .into_iter()
                .filter_map(|inl| match inl {
                    Inline::Link { dest, content, .. } => {
                        let label = match content.as_slice() {
                            [Inline::Text(t)] => t.clone(),
                            _ => String::new(),
                        };
                        Some((label, dest))
                    }
                    _ => None,
                })
                .collect()
        }

        assert_eq!(
            links("See HTTP://example.test now"),
            vec![(
                "HTTP://example.test".to_string(),
                "HTTP://example.test".to_string()
            )]
        );
        assert_eq!(
            links("See HTTPS://Example.COM/x now"),
            vec![(
                "HTTPS://Example.COM/x".to_string(),
                "HTTPS://Example.COM/x".to_string()
            )]
        );
        assert_eq!(
            links("See WWW.example.test now"),
            vec![(
                "WWW.example.test".to_string(),
                "http://WWW.example.test".to_string()
            )]
        );
        assert!(
            super::inline_text_needs_full_parse("See HTTP://example.test"),
            "uppercase scheme must not take the plain-text inline fast path"
        );
        assert!(super::inline_text_needs_full_parse("See WWW.example.test"));
    }

    #[test]
    fn bare_autolink_angle_bracket_enclosure_and_escaping() {
        use super::{is_char_escaped, parse_inlines};
        use crate::ast::Inline;

        let chars_escaped: Vec<char> = "\\< https://foo.bar >".chars().collect();
        assert_eq!(
            is_char_escaped(&chars_escaped, 1, &mut work(100)),
            Some(true)
        );
        let chars_unescaped: Vec<char> = "< https://foo.bar >".chars().collect();
        assert_eq!(
            is_char_escaped(&chars_unescaped, 0, &mut work(100)),
            Some(false)
        );
        let chars_double_bs: Vec<char> = "\\\\< https://foo.bar >".chars().collect();
        assert_eq!(
            is_char_escaped(&chars_double_bs, 2, &mut work(100)),
            Some(false)
        );

        let inlines = parse_inlines("< https://foo.bar >");
        assert!(
            !inlines.iter().any(|i| matches!(i, Inline::Link { .. })),
            "URL in unescaped < ... > must not be bare autolinked"
        );

        let inlines_email = parse_inlines("< foo@bar.com >");
        assert!(
            !inlines_email
                .iter()
                .any(|i| matches!(i, Inline::Link { .. })),
            "Email in unescaped < ... > must not be bare autolinked"
        );
    }

    #[test]
    fn rejected_email_candidates_consume_the_shared_work_budget() {
        for tail in ["@invalid", "@example.test_", " other@example.test"] {
            let source = format!("{}{tail}", "a_".repeat(4096));
            let chars: Vec<_> = source.chars().collect();
            let initial = chars.len() * INLINE_PARSE_WORK_MULTIPLIER;
            let mut budget = work(initial);
            let mut attempts = 0;
            for index in (0..8192).step_by(2) {
                attempts += 1;
                assert!(parse_bare_email_autolink(&chars, index, &mut budget).is_none());
                if budget.exhausted {
                    break;
                }
            }
            assert!(budget.exhausted, "unbounded failed scans: {tail:?}");
            // Each of the first ~64 attempts traverses nearly the whole run.
            // The cap is independent of wall-clock speed and the total number
            // of potential underscore boundaries in the paragraph.
            assert!(attempts <= INLINE_PARSE_WORK_MULTIPLIER + 2, "{attempts}");
            assert!(budget.remaining < initial);
        }
    }

    #[test]
    fn bare_autolink_scans_refuse_insufficient_budget_before_returning_a_link() {
        for source in [
            "alice@example.test",
            "alice@invalid",
            "alice without-at-sign",
        ] {
            let chars: Vec<_> = source.chars().collect();
            let mut budget = work(1);
            assert!(parse_bare_email_autolink(&chars, 0, &mut budget).is_none());
            assert!(budget.exhausted, "{source}");
        }
        for source in ["https://example.test/a(b)))", "www.example.test"] {
            let chars: Vec<_> = source.chars().collect();
            let mut budget = work(1);
            assert!(parse_bare_url_autolink(&chars, 0, &mut budget).is_none());
            assert!(budget.exhausted, "{source}");
        }
    }

    #[test]
    fn bare_autolink_angle_lookaround_and_escape_checks_are_charged() {
        use super::{bare_autolink_is_angle_attempt, is_char_escaped};

        let chars: Vec<_> = format!("<{}address >", " ".repeat(256)).chars().collect();
        let mut budget = work(16);
        assert_eq!(
            bare_autolink_is_angle_attempt(&chars, 257, 264, &mut budget),
            None
        );
        assert!(budget.exhausted);

        let chars: Vec<_> = format!("{}< address >", "\\".repeat(256)).chars().collect();
        let mut budget = work(16);
        assert_eq!(is_char_escaped(&chars, 256, &mut budget), None);
        assert!(budget.exhausted);

        let chars: Vec<_> = format!("< address{}>", " ".repeat(256)).chars().collect();
        let mut budget = work(16);
        assert_eq!(
            bare_autolink_is_angle_attempt(&chars, 2, 9, &mut budget),
            None
        );
        assert!(budget.exhausted);
    }

    #[test]
    fn char_slice_gate_matches_byte_gate_exactly() {
        // The nested inline entry gates on the char slice directly
        // (`inline_chars_needs_full_parse`); every other entry gates on the
        // encoded text's bytes (`inline_text_needs_full_parse`). The two must
        // agree on every input or nested spans would route differently than
        // top-level text with the same content.
        fn gates_agree(text: &str) -> bool {
            let chars = text.chars().collect::<Vec<_>>();
            super::inline_text_needs_full_parse(text)
                == super::inline_chars_needs_full_parse(&chars)
        }

        for src in [
            "",
            "plain ascii text",
            "a*b*c _d_ `code` ~~strike~~ [link](/u) <b> &amp;",
            "back\\slash and @at and $math$ and !bang",
            "See HTTP://example.test",
            "See http://example.test",
            "See https://example.test",
            "See WWW.example.test",
            "See www.example.test and www",
            "no scheme: //example.test",
            "almost:http:// x ttp:// x http:/ x http://",
            "htp:// http: // hTtP://Ex aMpLe",
            "\u{e9}http:// \u{e9}www. caf\u{e9}: caf\u{e9}.",
            "emoji \u{1f642} then http://x and www.y",
            "\u{1f680}\u{1f680}\u{1f680}:",
            "line\nbreak and line\rbreak",
        ] {
            assert!(gates_agree(src), "gate mismatch on {src:?}");
            // Every substring too: window boundaries at multibyte edges are
            // where byte-index and char-index reasoning could diverge.
            let chars: Vec<char> = src.chars().collect();
            for start in 0..chars.len() {
                for end in start..chars.len() {
                    let sub: String = chars[start..=end].iter().collect();
                    assert!(gates_agree(&sub), "gate mismatch on {sub:?} ({src:?})");
                }
            }
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod inline_recursion_tests {
    #[test]
    fn abandoned_inline_parse_rolls_back_only_its_own_destinations() {
        let hostile = format!("{}leaf{}", "[".repeat(32), "](/nested)".repeat(32));
        let source =
            format!("[before](/before)\n\n[discard](/discard) {hostile}\n\n[after](/after)");
        let spans = super::destination_spans(&source);
        let destinations: Vec<_> = spans.iter().map(|span| span.dest.as_str()).collect();
        assert_eq!(destinations, ["/before", "/after"]);
        for span in spans {
            assert_eq!(&source[span.range], span.dest);
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod emphasis_dos_tests {
    use super::{MAX_INLINE_NESTING_DEPTH, parse_inlines};
    use crate::ast::Inline;

    /// Deepest chain of nested emphasis/strong/strike in an inline list. (These
    /// tests only build `*`/`_`/`~~` nesting, so other recursive variants need
    /// not be walked; `fold` avoids an empty-input branch.)
    fn inline_depth(inlines: &[Inline]) -> usize {
        inlines
            .iter()
            .map(|i| match i {
                Inline::Emphasis(c) | Inline::Strong(c) | Inline::Strikethrough(c) => {
                    1 + inline_depth(c)
                }
                _ => 1,
            })
            .fold(0, usize::max)
    }

    #[test]
    fn deep_emphasis_run_is_depth_capped_not_stack_overflowing() {
        // ~1500 nesting levels would result without the cap. The cap flattens the
        // surplus to literal text (bounded depth), and the move-based wrapping
        // keeps it linear rather than re-cloning the growing subtree per pair.
        let stars = "*".repeat(3000);
        let out = parse_inlines(&format!("{stars}x{stars}"));
        assert!(!out.is_empty());
        assert!(
            inline_depth(&out) <= MAX_INLINE_NESTING_DEPTH + 1,
            "emphasis nesting {} exceeded cap {MAX_INLINE_NESTING_DEPTH}",
            inline_depth(&out)
        );
    }

    #[test]
    fn alternating_delimiter_runs_hit_backwalk_budget_and_stay_bounded() {
        // Alternating both-open-and-close runs make every closer walk back over the
        // opposite delimiter; the linear back-walk budget stops pairing before this
        // goes quadratic. The test completing is the proof it stays bounded.
        let open = "*_".repeat(20_000);
        let close = "_*".repeat(20_000);
        let out = parse_inlines(&format!("{open}x{close}"));
        assert!(!out.is_empty());
        assert!(inline_depth(&out) <= MAX_INLINE_NESTING_DEPTH + 1);
    }

    #[test]
    fn normal_emphasis_is_unaffected() {
        // The cap/budget never trip on ordinary input: exact shapes still hold.
        // `***c***` is <em><strong>c</strong></em> — strong inner, emphasis outer
        // (CommonMark consumes the delimiters nearest the content first).
        assert_eq!(
            parse_inlines("*a* **b** ***c***"),
            vec![
                Inline::Emphasis(vec![Inline::Text("a".into())]),
                Inline::Text(" ".into()),
                Inline::Strong(vec![Inline::Text("b".into())]),
                Inline::Text(" ".into()),
                Inline::Emphasis(vec![Inline::Strong(vec![Inline::Text("c".into())])]),
            ]
        );
    }

    #[test]
    fn strikethrough_and_emphasis_nest_and_measure() {
        // Exercises the shared strikethrough delimiter stack and the Strikethrough
        // arm of the depth measure, and confirms mixed nesting is preserved.
        let out = parse_inlines("~~a *b* c~~");
        assert_eq!(
            out,
            vec![Inline::Strikethrough(vec![
                Inline::Text("a ".into()),
                Inline::Emphasis(vec![Inline::Text("b".into())]),
                Inline::Text(" c".into()),
            ])]
        );
        assert_eq!(inline_depth(&out), 3);
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod char_ref_dos_tests {
    use super::{MAX_CHAR_REF_BODY_LEN, parse_character_reference, parse_inlines};
    use crate::ast::Inline;

    fn as_chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn valid_references_still_decode() {
        // Named, decimal, and hex forms all still resolve — the window cap is
        // wide enough for every valid reference.
        for (src, want) in [("&amp;", "&"), ("&#65;", "A"), ("&#x41;", "A")] {
            let cs = as_chars(src);
            let (out, next) = parse_character_reference(&cs, 0).expect(src);
            assert_eq!(out, want, "decoding {src}");
            assert_eq!(next, cs.len());
        }
    }

    #[test]
    fn longest_named_entity_is_within_the_window() {
        // The longest HTML5 named entity (31 chars) must still decode: the cap
        // must never be tighter than the real maximum body length.
        let src = "&CounterClockwiseContourIntegral;";
        let cs = as_chars(src);
        // body length (between & and ;) is 31, comfortably under the cap.
        assert!("CounterClockwiseContourIntegral".len() <= MAX_CHAR_REF_BODY_LEN);
        let (out, next) = parse_character_reference(&cs, 0).expect(src);
        assert_eq!(out, "\u{2233}"); // ∳ CONTOUR INTEGRAL (counterclockwise)
        assert_eq!(next, cs.len());
    }

    #[test]
    fn overlong_body_is_not_a_reference() {
        // A `;` beyond the spec-max window can never be a valid reference, so we
        // stop scanning and report "not a reference" (the `&` stays literal).
        let long = format!("&{};", "a".repeat(MAX_CHAR_REF_BODY_LEN + 1));
        assert!(parse_character_reference(&as_chars(&long), 0).is_none());
    }

    #[test]
    fn ampersand_dense_input_stays_linear_and_literal() {
        // The DoS shape: many `&` with no nearby `;`. Before the cap each `&`
        // scanned to end-of-input (O(n^2)); now each looks at most a fixed window
        // ahead. The test completing quickly is the proof it stays bounded, and
        // every `&` is preserved as literal text (no silent drop).
        let src = "&".repeat(200_000);
        let out = parse_inlines(&src);
        let text: String = out
            .iter()
            .map(|i| match i {
                Inline::Text(t) => t.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(text, src, "every ampersand must survive as literal text");
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod refdef_paragraph_tests {
    use super::{
        collect_link_references, line_is_paragraph_text, no_indent_paragraph_loop_fast_path,
        parse_document, parse_simple_ascii_reference_definition,
        parse_simple_ascii_reference_title_line, push_consumed_reference_range,
        reference_collector_needs_block_scan_after_indent,
        reference_collector_plain_line_fast_path,
        reference_collector_plain_nonblank_line_fast_path, source_lines, span_for_lines,
        table_body_row_starts_at, table_ends_at, table_extent,
    };
    use crate::{
        HtmlOptions,
        ast::{Block, Inline},
        render_html,
    };

    fn html(src: &str) -> String {
        render_html(src, &HtmlOptions::default()).unwrap()
    }

    #[test]
    fn a_refdef_cannot_interrupt_a_paragraph_and_its_line_is_kept() {
        // Regression: `foo\n[bar]: /url\nbaz` used to silently drop the middle
        // line. It must be preserved, stay in the paragraph, and define no link.
        let out = html("foo\n[bar]: /url\nbaz");
        assert!(
            out.contains("[bar]: /url"),
            "the interrupting ref-def line must be preserved as text: {out}"
        );
        assert!(
            !out.contains("href=\"/url\""),
            "a ref-def that interrupts a paragraph must not define a link"
        );
    }

    #[test]
    fn simple_ascii_reference_fast_path_covers_common_shape_and_defers_edges() {
        let (label, reference) =
            parse_simple_ascii_reference_definition(" [ Mixed\tCASE Label ]: <u v> \"Title\"")
                .expect("simple ASCII reference definition should fast-path");
        assert_eq!(label, "mixed case label");
        assert_eq!(reference.dest, "u v");
        assert_eq!(reference.title.as_deref(), Some("Title"));

        let (label, reference) =
            parse_simple_ascii_reference_definition("[home]: https://example.com 'Home'")
                .expect("simple bare destination should fast-path");
        assert_eq!(label, "home");
        assert_eq!(reference.dest, "https://example.com");
        assert_eq!(reference.title.as_deref(), Some("Home"));

        assert_eq!(
            parse_simple_ascii_reference_title_line("  (Two word title)").as_deref(),
            Some("Two word title")
        );

        for deferred in [
            "[a[b]c]: /u",
            "[a\\]b]: /u",
            "[é]: /u",
            "[a]: /u \"escaped \\\" title\"",
            "[a]: /u trailing",
        ] {
            assert!(
                parse_simple_ascii_reference_definition(deferred).is_none(),
                "complex or malformed shape should use the general parser: {deferred}"
            );
        }
        assert!(
            parse_simple_ascii_reference_title_line("\"escaped \\\" title\"").is_none(),
            "escaped titles stay on the general title parser"
        );
    }

    #[test]
    fn an_interrupting_refdef_does_not_resolve_a_later_use() {
        // CommonMark example 214: the text is preserved and the link is NOT
        // resolved because the definition never took effect.
        let out = html("Foo\n[bar]: /baz\n\n[bar]");
        assert!(
            out.contains("[bar]: /baz"),
            "definition text preserved: {out}"
        );
        assert!(
            !out.contains("href=\"/baz\""),
            "definition must not resolve"
        );
    }

    #[test]
    fn boundary_definitions_still_resolve() {
        // At the document start, after a blank line, and after a heading (all
        // block boundaries), a definition is still collected and resolves.
        assert!(html("[bar]: /url\n\n[bar]").contains("href=\"/url\""));
        assert!(html("intro\n\n[bar]: /url\n\n[bar]").contains("href=\"/url\""));
        assert!(html("# Heading\n[bar]: /url\n\n[bar]").contains("href=\"/url\""));
    }

    #[test]
    fn collect_removes_only_boundary_definitions() {
        // Leading definition consumed; the one after paragraph text is left in
        // the stream (it is a lazy continuation, not a definition).
        let (kept, refs, kept_reference_candidate, rebuilt_lines) =
            collect_link_references(vec!["[a]: /x", "text", "[b]: /y"]);
        assert!(refs.contains_key("a"), "leading definition collected");
        assert!(
            !refs.contains_key("b"),
            "interrupting definition not collected"
        );
        assert!(
            kept_reference_candidate,
            "the unconsumed paragraph continuation still contains a candidate"
        );
        assert_eq!(
            kept,
            vec!["text", "[b]: /y"],
            "only the leading def line removed"
        );
        assert!(
            rebuilt_lines,
            "consumed definition lines require a rebuilt line vector"
        );
    }

    #[test]
    fn collect_reports_no_candidate_when_all_definitions_are_removed() {
        let (kept, refs, kept_reference_candidate, rebuilt_lines) =
            collect_link_references(vec!["[a]: /x", "[b]: /y", "", "text"]);
        assert!(
            refs.contains_key("a"),
            "first boundary definition collected"
        );
        assert!(
            refs.contains_key("b"),
            "second boundary definition collected"
        );
        assert_eq!(kept, vec!["", "text"], "only non-definition lines remain");
        assert!(
            !kept_reference_candidate,
            "consumed definitions must not force the nested-reference walk"
        );
        assert!(
            rebuilt_lines,
            "consumed definition lines require a rebuilt line vector"
        );
    }

    #[test]
    fn collect_candidate_tracking_ignores_plain_inline_colons_but_keeps_container_refs() {
        let (kept, refs, kept_reference_candidate, rebuilt_lines) =
            collect_link_references(vec!["See [text]: not a boundary definition"]);
        assert!(refs.is_empty());
        assert_eq!(kept, vec!["See [text]: not a boundary definition"]);
        assert!(
            !kept_reference_candidate,
            "plain inline-looking text is not an unconsumed definition candidate"
        );
        assert!(
            !rebuilt_lines,
            "no consumed lines means the original line vector can be reused"
        );

        for (source, destination) in [
            ("> [a]: /quoted", "/quoted"),
            ("- [a]: /list", "/list"),
            ("[^note]: [a]: /café#part", "/café#part"),
        ] {
            let (kept, refs, kept_reference_candidate, rebuilt_lines) =
                collect_link_references(vec![source]);
            assert_eq!(refs.len(), 1, "one-pass container reference: {source:?}");
            assert_eq!(
                refs.get("a").map(|reference| reference.dest.as_str()),
                Some(destination),
                "container definitions are collected in the same source-ordered pass"
            );
            assert_eq!(kept, vec![source]);
            assert!(
                kept_reference_candidate,
                "container definition lines remain for the container's block parse"
            );
            assert!(
                !rebuilt_lines,
                "unconsumed container references should keep the original vector"
            );
            let spans = super::destination_spans(source);
            assert_eq!(spans.len(), 1, "tracked container reference: {source:?}");
            assert_eq!(spans[0].dest, destination);
            let start = source.find(destination).unwrap();
            assert_eq!(spans[0].range, start..start + destination.len());
            assert_eq!(&source[spans[0].range.clone()], destination);
        }

        let (kept, refs, kept_reference_candidate, rebuilt_lines) =
            collect_link_references(vec!["[a]: /x", "text", "[b]: /y"]);
        assert!(refs.contains_key("a"));
        assert_eq!(kept, vec!["text", "[b]: /y"]);
        assert!(
            kept_reference_candidate,
            "unconsumed reference-shaped continuations must stay conservative"
        );
        assert!(
            rebuilt_lines,
            "the leading consumed definition rebuilds lines"
        );
    }

    #[test]
    fn collect_reuses_original_line_vector_when_no_definitions_are_consumed() {
        let mut lines = Vec::with_capacity(8);
        lines.extend(["intro paragraph", "[ghost]: /kept as text"]);
        let original_ptr = lines.as_ptr();
        let original_capacity = lines.capacity();

        let (kept, refs, kept_reference_candidate, rebuilt_lines) = collect_link_references(lines);

        assert!(refs.is_empty(), "lazy continuation must not define a link");
        assert!(
            kept_reference_candidate,
            "the unconsumed reference-shaped line still needs nested scrutiny"
        );
        assert!(
            !rebuilt_lines,
            "no consumed definitions means no replacement line vector is allocated"
        );
        assert_eq!(kept, vec!["intro paragraph", "[ghost]: /kept as text"]);
        assert_eq!(kept.as_ptr(), original_ptr, "original Vec buffer reused");
        assert_eq!(
            kept.capacity(),
            original_capacity,
            "original Vec capacity preserved"
        );
    }

    #[test]
    fn line_classifier_distinguishes_text_from_block_openers() {
        assert!(line_is_paragraph_text("plain words"));
        // A ref-def-looking line is itself paragraph text (only its position
        // decides whether it is a definition).
        assert!(line_is_paragraph_text(
            "[looks like a ref]: but a continuation"
        ));
        assert!(!line_is_paragraph_text(""));
        assert!(!line_is_paragraph_text("# heading"));
        assert!(!line_is_paragraph_text("> quote"));
        assert!(!line_is_paragraph_text("---"));
        assert!(!line_is_paragraph_text("```"));
    }

    #[test]
    fn paragraph_loop_fast_path_keeps_possible_block_starters_slow() {
        for line in [
            "",
            " indented paragraph",
            "\tindented paragraph",
            "# heading",
            "> quote",
            "<div>",
            "```rust",
            "~~~",
            "===",
            "---",
            "- item",
            "* item",
            "_ _ _",
            "+ item",
            "1. item",
            "01) item",
            "1.",
        ] {
            assert!(
                !no_indent_paragraph_loop_fast_path(line, true),
                "{line:?} must stay on the full paragraph-interrupt classifier"
            );
        }

        for line in [
            "plain words",
            "(parenthetical continuation)",
            "[looks like a ref]: but is already inside a paragraph",
            "| table-looking | continuation |",
            "2. lazy ordered continuation",
            "1986. lazy ordered continuation",
            "1.not a list marker",
            "éclair continuation",
        ] {
            assert!(
                no_indent_paragraph_loop_fast_path(line, true),
                "{line:?} should bypass the block-start checks inside an open paragraph"
            );
        }

        assert!(
            !no_indent_paragraph_loop_fast_path("2. boundary ordered list", false),
            "digit-led boundary lines must not be classified as obvious paragraph starts"
        );
        assert!(
            no_indent_paragraph_loop_fast_path("(boundary paragraph)", false),
            "non-block-start punctuation can still use the first-line fast path"
        );
    }

    #[test]
    fn paragraph_loop_fast_path_preserves_ordered_list_boundaries() {
        let interrupt = html("Intro\n1. item");
        assert!(
            interrupt.contains("<p>Intro</p>") && interrupt.contains("<ol>"),
            "a start-1 marker must still interrupt a paragraph: {interrupt}"
        );

        let lazy = html("Intro\n2. lazy continuation");
        assert!(
            lazy.contains("<p>Intro\n2. lazy continuation</p>") && !lazy.contains("<ol"),
            "a non-1 marker cannot interrupt an open paragraph: {lazy}"
        );

        let boundary = html("2. boundary ordered list");
        assert!(
            boundary.contains("<ol start=\"2\">"),
            "a non-1 marker at a block boundary must still start a list: {boundary}"
        );
    }

    #[test]
    fn reference_collector_fast_path_ignores_inline_only_punctuation() {
        assert_eq!(reference_collector_plain_line_fast_path(""), Some(false));
        assert_eq!(reference_collector_plain_line_fast_path("   "), Some(false));
        assert_eq!(
            reference_collector_plain_line_fast_path("Version 2.0 (draft)! & contact@example.com"),
            Some(true)
        );
        assert_eq!(
            reference_collector_plain_line_fast_path("See <span> and [text]: not at boundary"),
            Some(true)
        );
        assert_eq!(
            reference_collector_plain_line_fast_path("    [code]: stays literal"),
            Some(false)
        );

        for line in [
            "# heading",
            "> quote",
            "```rust",
            "---",
            "1. item",
            "| a | b |",
            "[a]: /url",
            "<div>",
        ] {
            assert_eq!(
                reference_collector_plain_line_fast_path(line),
                None,
                "{line:?} must still use the full reference/block classifier"
            );
        }
    }

    #[test]
    fn reference_collector_nonblank_fast_path_matches_wrapper() {
        for line in [
            "Version 2.0 (draft)! & contact@example.com",
            "See <span> and [text]: not at boundary",
            "    [code]: stays literal",
            "# heading",
            "> quote",
            "```rust",
            "---",
            "1. item",
            "| a | b |",
            "[a]: /url",
            "<div>",
        ] {
            assert_eq!(
                reference_collector_plain_nonblank_line_fast_path(line),
                reference_collector_plain_line_fast_path(line),
                "nonblank fast path must preserve wrapper classification for {line:?}"
            );
        }
    }

    #[test]
    fn private_reference_and_table_helpers_cover_boundary_edges() {
        assert!(!reference_collector_needs_block_scan_after_indent("   ", 3));
        assert!(reference_collector_needs_block_scan_after_indent(
            "1. item", 0
        ));
        assert!(!reference_collector_needs_block_scan_after_indent(
            "1234567890. item",
            0
        ));

        let lines: Vec<_> = source_lines("alpha\nbeta")
            .iter()
            .map(|line| crate::span::SourceSpan::new(line.start, line.end))
            .collect();
        assert_eq!(span_for_lines(&[], 0, 1).len(), 0);
        assert_eq!(span_for_lines(&lines, 0, 0), span_for_lines(&lines, 0, 1));
        assert_eq!(span_for_lines(&lines, 1, 2).len(), "beta".len());

        let mut consumed = Vec::new();
        push_consumed_reference_range(&mut consumed, 2..2);
        assert!(consumed.is_empty());
        push_consumed_reference_range(&mut consumed, 1..2);
        push_consumed_reference_range(&mut consumed, 2..4);
        push_consumed_reference_range(&mut consumed, 6..7);
        assert_eq!(consumed, vec![1..4, 6..7]);

        assert!(!table_body_row_starts_at(&["| h |"], 1));
        assert!(!table_body_row_starts_at(&["| h |", ""], 1));
        assert!(table_body_row_starts_at(&["| h |", "plain"], 1));
        assert!(table_body_row_starts_at(&["| h |", "| c |"], 1));

        assert!(table_extent(crate::Profile::GfmPlus, &["| h |"]).is_none());
        assert_eq!(
            table_extent(crate::Profile::GfmPlus, &["plain", "| --- |"]),
            Some(2)
        );
        assert!(table_extent(crate::Profile::GfmPlus, &["| h |", "not delimiter"]).is_none());
        assert!(table_extent(crate::Profile::GfmPlus, &["| h | h2 |", "| --- |"]).is_none());
        assert_eq!(
            table_extent(
                crate::Profile::GfmPlus,
                &["| h |", "| --- |", "| c |", "after"]
            ),
            Some(4)
        );
        assert!(table_ends_at(
            crate::Profile::GfmPlus,
            &["| h |", "| --- |", "| c |"],
            3
        ));
        assert!(!table_ends_at(crate::Profile::GfmPlus, &["| h |"], 2));

        assert!(line_is_paragraph_text(" indented paragraph"));
        assert!(!line_is_paragraph_text("    indented code"));
        assert!(!line_is_paragraph_text("<div>"));
        assert!(!line_is_paragraph_text("1. list item"));
        assert!(line_is_paragraph_text("2. lazy ordered marker"));
    }

    #[test]
    fn a_definition_inside_a_blockquote_resolves_a_use_and_leaves_no_text() {
        // CommonMark example 218: a forward reference resolves against a
        // definition inside a blockquote, and the definition line does not
        // render as text (the blockquote body is emptied).
        let out = html("[foo]\n\n> [foo]: /url");
        assert!(out.contains("href=\"/url\""), "the use must resolve: {out}");
        assert!(
            !out.contains("[foo]: /url"),
            "the definition must not leak into the blockquote as text: {out}"
        );
    }

    #[test]
    fn a_definition_used_within_the_same_blockquote_still_resolves() {
        let out = html("> [foo]: /url\n>\n> see [foo]");
        assert!(out.contains("href=\"/url\""));
    }

    #[test]
    fn a_plain_blockquote_without_definitions_is_unchanged() {
        let out = html("> just a quote\n");
        assert!(out.contains("<blockquote>"));
        assert!(out.contains("just a quote"));
    }

    #[test]
    fn a_definition_inside_a_list_item_resolves_a_use_and_leaves_no_text() {
        // A definition inside a list item resolves a use (including a forward
        // reference) and does not render as text (the item body is emptied).
        let out = html("[foo]\n\n- [foo]: /url");
        assert!(out.contains("href=\"/url\""), "the use must resolve: {out}");
        assert!(
            !out.contains("[foo]: /url"),
            "the definition must not leak into the list item as text: {out}"
        );
    }

    #[test]
    fn a_top_level_definition_wins_over_nested_duplicates() {
        let out = html("[x]: /top\n\n> [x]: /quote\n\nuse [x]");
        assert!(
            out.contains("href=\"/top\""),
            "the top-level definition must resolve: {out}"
        );
        assert!(
            !out.contains("href=\"/quote\""),
            "a nested duplicate must not replace the first definition: {out}"
        );
    }

    #[test]
    fn the_first_sibling_nested_definition_wins() {
        let out = html("- [x]: /first\n- [x]: /second\n\nuse [x]");
        assert!(
            out.contains("href=\"/first\""),
            "the first list item definition must resolve: {out}"
        );
        assert!(
            !out.contains("href=\"/second\""),
            "a later sibling definition must not replace it: {out}"
        );
    }

    #[test]
    fn an_outer_nested_definition_wins_over_a_deeper_duplicate() {
        let out = html("> [x]: /outer\n> > [x]: /inner\n\nuse [x]");
        assert!(
            out.contains("href=\"/outer\""),
            "the outer container definition must resolve before recursion: {out}"
        );
        assert!(
            !out.contains("href=\"/inner\""),
            "a deeper duplicate must not replace it: {out}"
        );
    }

    #[test]
    fn a_plain_list_without_definitions_is_unchanged() {
        let out = html("- one\n- two\n");
        assert!(out.contains("<li>one</li>"));
        assert!(out.contains("<li>two</li>"));
    }

    #[test]
    fn a_definition_after_a_setext_underline_is_collected() {
        // `foo\n===` is a setext heading (a complete block), so a following
        // definition is at a block boundary and must resolve — not be absorbed
        // as a lazy continuation of the (now-closed) paragraph.
        let out = html("foo\n===\n[bar]: /url\n\nsee [bar]");
        assert!(out.contains("<h1"), "foo\\n=== is a setext h1: {out}");
        assert!(
            out.contains("href=\"/url\""),
            "the def after === must resolve: {out}"
        );
        // A `===` that does NOT follow paragraph text is itself a paragraph, so a
        // following def-looking line is a lazy continuation (not a definition).
        assert!(!html("===\n[x]: /y\n\n[x]").contains("href=\"/y\""));
    }

    #[test]
    fn a_definition_after_a_table_is_collected() {
        // A GFM table is a distinct block, so a following definition is at a
        // block boundary and must resolve — not be absorbed as a continuation of
        // a paragraph the table's rows were mistaken for.
        let out = html("| a | b |\n| --- | --- |\n[x]: /y\n\nsee [x]");
        assert!(out.contains("<table"), "the table must render: {out}");
        assert!(
            out.contains("href=\"/y\""),
            "the def after the table must resolve: {out}"
        );
        // A pipe line that is NOT a table (no delimiter row) is ordinary text, so
        // a def-looking line right after it is a lazy continuation, not a def.
        assert!(!html("a | b\n[x]: /y\n\n[x]").contains("href=\"/y\""));
    }

    #[test]
    fn table_extent_requires_the_same_explicit_pipe_guard_as_the_block_parser() {
        // The extent-only helper feeds reference-stripping boundary preservation.
        // It must mirror the actual parse entry guard: the header or delimiter
        // must contain an explicit pipe. Otherwise setext shapes
        // like `Title\n---` look like one-column tables to the helper alone.
        assert_eq!(
            table_extent(crate::Profile::GfmPlus, &["Title", "---"]),
            None
        );
        assert_eq!(
            table_extent(crate::Profile::GfmPlus, &["Title", "---", "| body |"]),
            None
        );
        assert_eq!(
            table_extent(crate::Profile::GfmPlus, &["| Title |", "| --- |"]),
            Some(2)
        );
        assert_eq!(
            table_extent(crate::Profile::GfmPlus, &["Title", "| --- |"]),
            Some(2)
        );
    }

    #[test]
    fn local_table_end_detection_tolerates_prior_non_table_pipe_text() {
        let lines = [
            "ordinary | pipe text",
            "| a | b |",
            "| - | - |",
            "| 1 | 2 |",
            "[x]: /y",
            "| c | d |",
        ];

        assert!(table_ends_at(crate::Profile::GfmPlus, &lines, 4));
        assert!(!table_ends_at(crate::Profile::GfmPlus, &lines, 1));
        assert!(!table_ends_at(crate::Profile::GfmPlus, &lines, 5));
    }

    #[test]
    fn a_definition_between_adjacent_tables_preserves_the_table_boundary() {
        let doc = parse_document(
            "| a | b |\n\
             | - | - |\n\
             | 1 | 2 |\n\
             [x]: /y\n\
             | c | d |\n\
             | - | - |\n\
             | 3 | 4 |\n\
             \n\
             use [x]",
        );

        assert_eq!(
            doc.blocks.len(),
            3,
            "expected two tables plus one paragraph: {doc:#?}"
        );

        let Block::Table(first) = &doc.blocks[0] else {
            panic!("first block should be a table: {doc:#?}");
        };
        assert_eq!(
            first.rows.len(),
            1,
            "the second table must not be consumed as body rows"
        );

        let Block::Table(second) = &doc.blocks[1] else {
            panic!("second block should be a table: {doc:#?}");
        };
        assert_eq!(second.rows.len(), 1);

        let Block::Paragraph(inlines) = &doc.blocks[2] else {
            panic!("third block should be a paragraph: {doc:#?}");
        };
        assert!(
            inlines
                .iter()
                .any(|inline| matches!(inline, Inline::Link { dest, .. } if dest == "/y")),
            "the stripped definition should still resolve the later link: {inlines:#?}"
        );
    }

    #[test]
    fn a_multiline_definition_between_adjacent_tables_preserves_the_table_boundary() {
        let doc = parse_document(
            "| a | b |\n\
             | - | - |\n\
             | 1 | 2 |\n\
             [x]: /y\n\
             \"Title\"\n\
             | c | d |\n\
             | - | - |\n\
             | 3 | 4 |\n\
             \n\
             use [x]",
        );

        assert_eq!(
            doc.blocks.len(),
            3,
            "expected two tables plus one paragraph: {doc:#?}"
        );

        let Block::Table(first) = &doc.blocks[0] else {
            panic!("first block should be a table: {doc:#?}");
        };
        assert_eq!(
            first.rows.len(),
            1,
            "the second table must not be consumed as body rows"
        );

        let Block::Table(second) = &doc.blocks[1] else {
            panic!("second block should be a table: {doc:#?}");
        };
        assert_eq!(second.rows.len(), 1);

        let Block::Paragraph(inlines) = &doc.blocks[2] else {
            panic!("third block should be a paragraph: {doc:#?}");
        };
        assert!(
            inlines.iter().any(|inline| matches!(
                inline,
                Inline::Link { dest, title, .. }
                    if dest == "/y" && title.as_deref() == Some("Title")
            )),
            "the stripped multiline definition should still resolve the later link: {inlines:#?}"
        );
    }

    #[test]
    fn a_definition_after_a_table_preserves_a_following_pipe_paragraph_boundary() {
        let doc = parse_document(
            "| a | b |\n\
             | - | - |\n\
             | 1 | 2 |\n\
             [x]: /y\n\
             | c | d |\n\
             \n\
             use [x]",
        );

        assert_eq!(
            doc.blocks.len(),
            3,
            "expected one table, one paragraph, and one link paragraph: {doc:#?}"
        );

        let Block::Table(first) = &doc.blocks[0] else {
            panic!("first block should be a table: {doc:#?}");
        };
        assert_eq!(
            first.rows.len(),
            1,
            "the pipe paragraph after the stripped definition must not merge into the table"
        );

        let Block::Paragraph(pipe_paragraph) = &doc.blocks[1] else {
            panic!("second block should be a paragraph: {doc:#?}");
        };
        assert!(
            pipe_paragraph
                .iter()
                .any(|inline| matches!(inline, Inline::Text(text) if text.contains("| c | d |"))),
            "the following pipe line must remain paragraph text: {pipe_paragraph:#?}"
        );

        let Block::Paragraph(link_paragraph) = &doc.blocks[2] else {
            panic!("third block should be a paragraph: {doc:#?}");
        };
        assert!(
            link_paragraph
                .iter()
                .any(|inline| matches!(inline, Inline::Link { dest, .. } if dest == "/y")),
            "the stripped definition should still resolve the later link: {link_paragraph:#?}"
        );
    }

    #[test]
    fn a_definition_inside_an_html_block_is_not_collected() {
        // HTML block contents are literal; a `[x]: /y` / `> [x]: /y` /
        // `- [x]: /y` line inside raw HTML is not a definition, so a later use
        // stays literal (matches the block parser, which treats the block as raw).
        for src in [
            "<div>\n[foo]: /url\n</div>\n\n[foo]",
            "<div>\n- [foo]: /url\n</div>\n\n[foo]",
            "<div>\n> [foo]: /url\n</div>\n\n[foo]",
        ] {
            assert!(
                !html(src).contains("href=\"/url\""),
                "def inside an HTML block must not resolve: {src}"
            );
        }
    }

    #[test]
    fn a_definition_looking_line_in_indented_code_is_not_collected() {
        // A `> [x]: /y` / `- [x]: /y` line inside an INDENTED CODE block is
        // literal code, not a nested-container definition — nested collection
        // must mirror the block parser (indented code beats blockquote/list), so
        // the use stays unresolved and the text stays in the code block.
        let bq = html("text\n\n    > [x]: /y\n\n[x]");
        assert!(
            bq.contains("<code>&gt; [x]: /y"),
            "the line stays as code: {bq}"
        );
        assert!(
            !bq.contains("href=\"/y\""),
            "the code def must NOT resolve: {bq}"
        );

        let li = html("text\n\n    - [y]: /z\n\n[y]");
        assert!(li.contains("<code>- [y]: /z"));
        assert!(!li.contains("href=\"/z\""));
    }

    #[test]
    fn an_ordered_marker_that_cannot_interrupt_a_paragraph_defines_no_nested_ref() {
        // 2nd-review: `text\n2. [foo]: /y` — an ordered marker starting at a number
        // other than 1 cannot interrupt a paragraph, so `2. [foo]: /y` is a lazy
        // continuation, not a list item. The nested collector must not harvest
        // `[foo]` (which phantom-linked it while the text still rendered).
        let out = html("text\n2. [foo]: /y\n\nuse [foo]");
        assert!(
            !out.contains("href=\"/y\""),
            "a non-interrupting ordered marker defines no ref: {out}"
        );
        assert!(
            out.contains("2. [foo]: /y"),
            "the paragraph text must be preserved: {out}"
        );
        // Control: `1.` *can* interrupt a paragraph, so its item body's def resolves.
        assert!(html("text\n1. [foo]: /y\n\nuse [foo]").contains("href=\"/y\""));
        // Control: a setext underline closes the paragraph, so an ordered marker
        // after it (even start != 1) is a list at a block boundary — its nested
        // definition must still be collected and resolve.
        assert!(html("foo\n===\n2. [bar]: /z\n\nuse [bar]").contains("href=\"/z\""));
        // Control: a GFM table is a distinct block, so an ordered marker right
        // after it is also a list at a boundary — its nested def must resolve.
        assert!(html("| a | b |\n| - | - |\n2. [baz]: /w\n\nuse [baz]").contains("href=\"/w\""));
    }

    #[test]
    fn a_refdef_lazily_continuing_a_blockquote_is_not_stripped() {
        // 2nd-review: `> quote\n[x]: /y` — the second line lazily continues the
        // quote's open paragraph, so it is NOT a boundary definition. It must stay
        // inside the blockquote (it was silently deleted and `x` phantom-defined).
        let out = html("> quote\n[x]: /y\n\nuse [x]");
        assert!(
            !out.contains("href=\"/y\""),
            "a lazy-continuation ref-def must not resolve: {out}"
        );
        assert!(
            out.contains("[x]: /y"),
            "the lazy-continuation line must be preserved in the quote: {out}"
        );
        // A blank line closes the quote's paragraph, so a following def is at a
        // boundary and resolves.
        assert!(html("> quote\n\n[x]: /y\n\nuse [x]").contains("href=\"/y\""));
        // A def after a quoted heading (no blank) is at a boundary too — the
        // previous quoted line is not an open paragraph — so it resolves.
        assert!(html("> # H\n[x]: /y\n\nuse [x]").contains("href=\"/y\""));
    }

    #[test]
    fn a_refdef_after_indented_code_is_collected_not_swallowed_as_html() {
        // 2nd-review: `    <div>` is indented code, not an HTML block. The top-level
        // collector must check indented code before HTML (as the block parser
        // does), or the blank-terminated HTML-block skip swallows the following
        // real definition and it is dropped.
        let out = html("    <div>\n[x]: /y\n\nsee [x]");
        assert!(out.contains("<pre><code>&lt;div&gt;"), "div is code: {out}");
        assert!(
            out.contains("href=\"/y\""),
            "the def after indented code must resolve: {out}"
        );
    }

    #[test]
    fn a_task_checkbox_requires_trailing_whitespace() {
        use super::split_task_marker;
        // GFM: the checkbox must be followed by whitespace or end-of-line.
        assert_eq!(split_task_marker("[x] done"), (Some(true), "done"));
        assert_eq!(split_task_marker("[ ] todo"), (Some(false), "todo"));
        assert_eq!(split_task_marker("[x]"), (Some(true), ""));
        assert_eq!(split_task_marker("[X]\tt"), (Some(true), "t"));
        // Not a checkbox: a non-whitespace character follows `]`.
        assert_eq!(split_task_marker("[x]foo"), (None, "[x]foo"));
        assert_eq!(split_task_marker("[x]: /url"), (None, "[x]: /url"));
    }

    #[test]
    fn a_list_item_that_is_a_refdef_beginning_with_a_checkbox_glyph_resolves() {
        // 2nd-review: `- [x]: /y` is a list item containing the definition
        // `[x]: /y` (label "x"), not a task checkbox with body ": /y". The def must
        // be collected so a use resolves, and no checkbox is emitted.
        let out = html("- [x]: /y\n\nsee [x]");
        assert!(
            out.contains("href=\"/y\""),
            "the list-item def must resolve: {out}"
        );
        assert!(!out.contains("<input"), "`[x]:` is not a checkbox: {out}");
        // A real checkbox (with the required space) still renders as a task item.
        assert!(html("- [x] done").contains("type=\"checkbox\""));
        // `[x]foo` (no space) is literal text, not a checkbox.
        let lit = html("- [x]foo");
        assert!(
            lit.contains("[x]foo"),
            "no-space checkbox is literal: {lit}"
        );
        assert!(!lit.contains("<input"), "no phantom checkbox: {lit}");
    }

    #[test]
    fn a_boundary_def_before_an_ordered_marker_inside_a_blockquote_keeps_both() {
        // CommonMark 0.31.2: a leading reference definition does not end the
        // paragraph it begins, so an immediately following non-`1.` ordered
        // marker stays literal paragraph content rather than starting a list.
        let out = html("> [a]: /x\n> 2. [b]: /y\n\n[a] and [b]");
        assert!(out.contains("href=\"/x\""), "first def resolves: {out}");
        assert!(
            !out.contains("href=\"/y\"") && out.contains("<p>2. [b]: /y</p>"),
            "no-blank non-1 ordered marker stays literal paragraph text: {out}"
        );
        // With an explicit blank line inside the blockquote, `2.` starts a
        // real ordered list at a block boundary and its nested def resolves.
        let blank_sep = html("> [a]: /x\n>\n> 2. [b]: /y\n\n[a] and [b]");
        assert!(
            blank_sep.contains("href=\"/x\"") && blank_sep.contains("href=\"/y\""),
            "blank-separated nested def resolves: {blank_sep}"
        );
        // Same shape with a table between the def and the marker (resets state).
        let t = html("> [a]: /x\n> | h |\n> | - |\n> 2. [b]: /y\n\n[a] and [b]");
        assert!(
            t.contains("href=\"/x\"") && t.contains("href=\"/y\""),
            "{t}"
        );
        // Two-line titled refdef without a blank line keeps the following `2.`
        // marker in the same paragraph; with a blank line, both resolve.
        let titled = html("> [a]: /x\n> \"title for a\"\n> 2. [b]: /y\n\n[a] and [b]");
        assert!(
            titled.contains("title=\"title for a\"")
                && !titled.contains("href=\"/y\"")
                && titled.contains("<p>2. [b]: /y</p>"),
            "{titled}"
        );
        let titled_blank = html("> [a]: /x\n> \"title for a\"\n>\n> 2. [b]: /y\n\n[a] and [b]");
        assert!(
            titled_blank.contains("title=\"title for a\"") && titled_blank.contains("href=\"/y\""),
            "{titled_blank}"
        );
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod line_split_tests {
    use super::{logical_line_capacity_hint, split_logical_lines};

    #[test]
    fn split_logical_lines_matches_std_lines_for_edge_shapes() {
        for src in [
            "",
            "\n",
            "alpha",
            "alpha\n",
            "alpha\nbeta",
            "alpha\r\nbeta\r\n",
            "\u{feff}alpha\nbeta",
            "alpha\n\nbeta\r\ngamma",
        ] {
            assert_eq!(split_logical_lines(src), src.lines().collect::<Vec<_>>());
        }
    }

    #[test]
    fn logical_line_capacity_hint_is_bounded_and_nonzero_for_nonempty_inputs() {
        assert_eq!(logical_line_capacity_hint(0), 0);
        assert_eq!(logical_line_capacity_hint(1), 1);
        assert_eq!(logical_line_capacity_hint(24), 2);
        assert_eq!(logical_line_capacity_hint(usize::MAX), 65_536);
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod inline_helper_branch_tests {
    use super::{
        INLINE_PARSE_CACHE_MAX_ENTRIES, INLINE_PARSE_CACHE_MAX_KEY_BYTES,
        INLINE_PARSE_CACHE_MAX_TOTAL_KEY_BYTES, INLINE_PARSE_CACHE_MAX_TRACKED_HASHES,
        INLINE_PARSE_CACHE_MIN_BYTES, INLINE_PARSE_WORK_MULTIPLIER, InlineParseCache,
        InlineWorkBudget, collect_inline_chars_from_text, inline_cache_size_allows,
        inline_cache_text_hash, inline_http_scheme_before_colon, is_email_autolink,
        parse_angle_link_destination, parse_bare_url_autolink, parse_inlines,
        reference_collector_ordered_marker_candidate,
    };
    use crate::ast::Inline;

    #[test]
    fn private_inline_helpers_cover_rejection_and_decoding_edges() {
        assert!(reference_collector_ordered_marker_candidate(
            b"123456789. item"
        ));
        assert!(!reference_collector_ordered_marker_candidate(b""));
        assert!(!reference_collector_ordered_marker_candidate(
            b"1234567890. item"
        ));

        assert!(inline_http_scheme_before_colon(b"http://example", 4));
        assert!(inline_http_scheme_before_colon(b"https://example", 5));
        assert!(!inline_http_scheme_before_colon(b"ftp://example", 3));

        assert_eq!(parse_inlines("a_b"), vec![Inline::Text("a_b".into())]);
        assert_eq!(
            parse_inlines("_a_"),
            vec![Inline::Emphasis(vec![Inline::Text("a".into())])]
        );

        assert!(is_email_autolink("a@b.com"));
        assert!(!is_email_autolink("@b.com"));
        assert!(!is_email_autolink("a@"));

        let mut pos = 0usize;
        let decoded = parse_angle_link_destination(
            &"<http://e.test?a=1&amp;b=2>".chars().collect::<Vec<_>>(),
            &mut pos,
        )
        .expect("angle destination");
        assert_eq!(decoded, "http://e.test?a=1&b=2");

        let url_chars = "see http://example.test<x".chars().collect::<Vec<_>>();
        let mut work = InlineWorkBudget {
            remaining: url_chars.len() * INLINE_PARSE_WORK_MULTIPLIER,
            ..InlineWorkBudget::default()
        };
        let found =
            parse_bare_url_autolink(&url_chars, 4, &mut work).expect("bare url before angle");
        assert_eq!(found.0, "http://example.test");
        assert_eq!(found.2, "http://example.test".len() + 4);
    }

    #[test]
    fn inline_parse_cache_bounds_and_duplicate_inserts_are_explicit() {
        assert!(!inline_cache_size_allows(""));
        assert!(!inline_cache_size_allows(
            &"x".repeat(INLINE_PARSE_CACHE_MIN_BYTES - 1)
        ));
        assert!(inline_cache_size_allows(
            &"x".repeat(INLINE_PARSE_CACHE_MIN_BYTES)
        ));
        assert!(inline_cache_size_allows(
            &"x".repeat(INLINE_PARSE_CACHE_MAX_KEY_BYTES)
        ));
        assert!(!inline_cache_size_allows(
            &"x".repeat(INLINE_PARSE_CACHE_MAX_KEY_BYTES + 1)
        ));

        let mut cache = InlineParseCache::default();
        let key = "0123456789abcdef";
        cache.insert(key, &[Inline::Text("first".to_string())], None);
        cache.insert(key, &[Inline::Text("second".to_string())], None);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(
            cache.get(key),
            Some((vec![Inline::Text("first".to_string())], None))
        );

        cache.total_key_bytes = INLINE_PARSE_CACHE_MAX_TOTAL_KEY_BYTES - 1;
        cache.insert(
            "another-sixteen",
            &[Inline::Text("ignored".to_string())],
            None,
        );
        assert_eq!(cache.entries.len(), 1);

        let mut full = InlineParseCache::default();
        for idx in 0..INLINE_PARSE_CACHE_MAX_ENTRIES {
            let key = format!("cache-key-{idx:04}");
            full.insert(&key, &[Inline::Text(key.clone())], None);
        }
        assert_eq!(full.entries.len(), INLINE_PARSE_CACHE_MAX_ENTRIES);
        full.insert(
            "cache-key-overflow",
            &[Inline::Text("ignored".to_string())],
            None,
        );
        assert_eq!(full.entries.len(), INLINE_PARSE_CACHE_MAX_ENTRIES);
    }

    #[test]
    fn inline_parse_cache_admits_only_on_second_sighting() {
        let mut cache = InlineParseCache::default();
        let key = "0123456789abcdef";
        assert!(!cache.admit(key), "first sighting must not admit");
        assert!(
            cache.entries.is_empty(),
            "nothing may be stored before admission"
        );
        assert!(cache.admit(key), "second sighting admits");
        cache.insert(key, &[Inline::Text("stored".to_string())], None);
        assert_eq!(
            cache.get(key),
            Some((vec![Inline::Text("stored".to_string())], None))
        );

        let other = "another sixteen";
        assert!(!cache.admit(other), "a different text starts fresh");
        assert!(cache.admit(other));

        let mut full = InlineParseCache {
            seen_hashes: vec![inline_cache_text_hash(key); INLINE_PARSE_CACHE_MAX_TRACKED_HASHES],
            ..InlineParseCache::default()
        };
        assert!(
            full.admit(key),
            "a tracked hash still admits at tracker capacity"
        );
        assert_eq!(
            full.seen_hashes.len(),
            INLINE_PARSE_CACHE_MAX_TRACKED_HASHES,
            "the admission hit path must not grow the tracker"
        );
        let fresh = "a-fresh-sixteen";
        assert!(
            !full.admit(fresh),
            "an untracked hash at capacity clears the tracker and starts fresh"
        );
        assert!(full.admit(fresh));
    }

    #[test]
    fn collect_inline_chars_from_text_matches_chars_collect() {
        for src in [
            "",
            "plain ascii",
            "**strong** [link](https://example.test) `code`",
            "line one\nline two  \nline three",
            "emoji \u{1f642} and accents caf\u{e9}",
            "mix [\u{1f680}](dest) &amp; user@example.test",
        ] {
            let collected = collect_inline_chars_from_text(src);
            assert_eq!(collected, src.chars().collect::<Vec<_>>(), "{src:?}");
            assert!(
                collected.capacity() >= src.len(),
                "single-line inline collection should preallocate from byte length"
            );
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod unicode_flanking_tests {
    use crate::{HtmlOptions, render_html};

    fn html(src: &str) -> String {
        render_html(src, &HtmlOptions::default()).unwrap()
    }

    #[test]
    fn a_unicode_symbol_next_to_a_delimiter_suppresses_emphasis() {
        // CommonMark example 354: a symbol (Sc) counts as punctuation for
        // flanking, so `*£*bravo.` stays literal rather than emphasizing `£`.
        assert!(html("*£*bravo.").contains("*£*bravo."));
        assert!(!html("*£*bravo.").contains("<em>£</em>"));
        assert!(html("*€*charlie.").contains("*€*charlie."));
    }

    #[test]
    fn ordinary_emphasis_and_ascii_punctuation_are_unchanged() {
        assert!(html("a *em* b").contains("<em>em</em>"));
        // ASCII punctuation adjacency was already handled and must stay literal.
        assert!(html("*$*alpha.").contains("*$*alpha."));
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod fenced_indent_tests {
    use super::strip_fence_indent;
    use crate::{HtmlOptions, render_html};

    fn html(src: &str) -> String {
        render_html(src, &HtmlOptions::default()).unwrap()
    }

    #[test]
    fn strips_up_to_n_leading_space_columns() {
        assert_eq!(strip_fence_indent("  code", 2), "code");
        assert_eq!(strip_fence_indent("    code", 2), "  code"); // only 2 removed
        assert_eq!(strip_fence_indent("code", 2), "code"); // fewer than n present
        assert_eq!(strip_fence_indent(" code", 0), " code"); // n == 0 is a no-op
    }

    #[test]
    fn a_leading_tab_is_removed_whole_or_not_at_all() {
        // A tab spans to the next 4-column stop; with only 3 columns to strip it
        // is left intact rather than partially removed.
        assert_eq!(strip_fence_indent("\tcode", 3), "\tcode");
        // With a 4-column budget the whole tab is removed.
        assert_eq!(strip_fence_indent("\tcode", 4), "code");
    }

    #[test]
    fn indented_fence_content_is_dedented_but_an_unindented_fence_is_verbatim() {
        // The opening fence's indentation (2) is stripped from each content line.
        assert!(html("  ```\n  code\n  ```").contains("<code>code\n</code>"));
        // A fence with no indentation preserves the content's own leading spaces.
        assert!(html("```\n  code\n```").contains("<code>  code\n</code>"));
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod bracket_tests {
    use super::{
        BracketPairs, CompactTable, InlineWorkBudget, PairTable, WideTable, compute_bracket_pairs,
        compute_bracket_pairs_in, normalize_reference_label_chars,
    };
    use crate::{HtmlOptions, render_html};

    fn work() -> InlineWorkBudget {
        InlineWorkBudget {
            remaining: usize::MAX,
            ..InlineWorkBudget::default()
        }
    }

    fn pairs(s: &str) -> Vec<Option<usize>> {
        let chars = s.chars().collect::<Vec<char>>();
        let table = compute_bracket_pairs(&chars, &super::ReferenceMap::new(), &mut work());
        (0..chars.len()).map(|i| table.partner(i)).collect()
    }

    #[test]
    fn bracket_pair_representations_agree_and_route_compact() {
        // Battery: nesting, escapes, unmatched opens/closes, images, empty,
        // dense-degenerate shapes. Both storage representations monomorphize
        // from the same loop; this pins that they answer identically at every
        // index (including one-past-end, the OOB lookup consumers can make).
        let battery = [
            "",
            "[",
            "]",
            "][",
            "[][]",
            "[a]",
            "[[x]]",
            "\\[\\]",
            "[\\]]",
            "[a\\]b]",
            "[[[]]]][",
            "![[x]](y)",
            "[text][label]",
            "[[[[[[[[[a]]]]]]]]]",
            "[a](/u) [b](/v)",
            "[[[[",
            "]]]]",
        ];
        for src in battery {
            let chars = src.chars().collect::<Vec<char>>();
            let compact = compute_bracket_pairs_in::<CompactTable>(
                &chars,
                &super::ReferenceMap::new(),
                &mut work(),
                0,
                None,
                None,
            );
            let wide = compute_bracket_pairs_in::<WideTable>(
                &chars,
                &super::ReferenceMap::new(),
                &mut work(),
                0,
                None,
                None,
            );
            for i in 0..=chars.len() {
                assert_eq!(
                    compact.partner(i),
                    wide.partner(i),
                    "storage mismatch at {i} in {src:?}"
                );
            }
            // Every testable slice routes to the compact 4-byte table (len is
            // far below the u32::MAX guard), and the routed entry answers
            // exactly what both raw representations compute.
            match compute_bracket_pairs(&chars, &super::ReferenceMap::new(), &mut work()) {
                BracketPairs::Compact(table) => {
                    let routed = BracketPairs::Compact(table);
                    for i in 0..=chars.len() {
                        assert_eq!(
                            routed.partner(i),
                            wide.partner(i),
                            "routed mismatch at {i} in {src:?}"
                        );
                    }
                }
                BracketPairs::Wide(_) => {
                    unreachable!("test-length slices must route Compact");
                }
            }
        }
    }

    fn normalized_label(s: &str) -> Option<String> {
        normalize_reference_label_chars(&s.chars().collect::<Vec<char>>())
    }

    #[test]
    fn bracket_pairs_handle_nesting_escapes_and_unmatched() {
        // simple pair
        assert_eq!(pairs("[a]"), vec![Some(2), None, None]);
        // nested: outer 0->4, inner 1->3
        let nested = pairs("[[x]]");
        assert_eq!((nested[0], nested[1]), (Some(4), Some(3)));
        // a lone `]` pops nothing; a lone `[` never closes
        assert_eq!(pairs("]["), vec![None, None]);
        // escaped brackets are inert (`\` skips the next char)
        assert_eq!(pairs("\\[\\]"), vec![None, None, None, None]);
    }

    #[test]
    fn reference_links_resolve_across_forms() {
        let opts = HtmlOptions::default();
        for src in [
            "[foo]\n\n[foo]: /u",      // shortcut
            "[foo][]\n\n[foo]: /u",    // collapsed
            "[bar][foo]\n\n[foo]: /u", // full
        ] {
            let html = render_html(src, &opts).unwrap_or_default();
            assert!(html.contains("href=\"/u\""), "did not resolve: {src:?}");
        }
    }

    #[test]
    fn reference_label_normalization_trims_folds_and_collapses_whitespace() {
        assert_eq!(
            normalized_label("  Mixed\tCASE  Label  "),
            Some(String::from("mixed case label"))
        );
        assert_eq!(normalized_label(" \t "), None);

        let opts = HtmlOptions::default();
        let html = render_html(
            "[text][ Mixed\tCASE  Label ]\n\n[mixed case label]: /u",
            &opts,
        )
        .unwrap_or_default();
        assert!(
            html.contains("href=\"/u\""),
            "full reference labels must keep normalized lookup semantics: {html}"
        );
    }

    #[test]
    fn over_long_reference_label_does_not_resolve() {
        let opts = HtmlOptions::default();
        let long = "a".repeat(1000); // exceeds the 999-char CommonMark label cap
        // shortcut with an over-long label
        let html = render_html(&format!("[{long}]\n\n[{long}]: /u"), &opts).unwrap_or_default();
        assert!(
            !html.contains("href=\"/u\""),
            "over-long shortcut label resolved"
        );
        // full form with an over-long explicit label
        let html2 = render_html(&format!("[x][{long}]\n\n[{long}]: /u"), &opts).unwrap_or_default();
        assert!(
            !html2.contains("href=\"/u\""),
            "over-long full label resolved"
        );
    }

    #[test]
    fn code_span_closer_must_be_a_maximal_run() {
        // A span opened by N backticks closes only on a maximal run of exactly N.
        // Previously the closer scan matched inside a longer run, so a single
        // backtick "closed" mid `` `` `` and corrupted ordinary input.
        let h = |s: &str| render_html(s, &HtmlOptions::default()).unwrap_or_default();
        // Single ` cannot close on a `` `` `` run: the ` stays literal, `` `` `` forms the span.
        let a = h("`foo``bar``");
        assert!(a.contains("`foo<code>bar</code>"), "{a}");
        // ` a `` -> no single-backtick closer exists, so everything is literal.
        let b = h("`a``");
        assert!(!b.contains("<code>"), "{b}");
        // A `` `` `` span keeps a longer interior run verbatim.
        let c = h("``x```y``");
        assert!(c.contains("<code>x```y</code>"), "{c}");
        // Equal-length open/close still works.
        assert!(h("`code`").contains("<code>code</code>"));
        assert!(h("``a`b``").contains("<code>a`b</code>"));
    }

    #[test]
    fn a_link_cannot_contain_another_link() {
        // CommonMark: links do not nest. The inner link wins; the outer brackets
        // stay literal (never emit nested <a>).
        let h = |s: &str| render_html(s, &HtmlOptions::default()).unwrap_or_default();
        let nested = h("[foo [bar](/uri)](/uri)");
        assert!(
            nested.contains("[foo <a href=\"/uri\">bar</a>](/uri)"),
            "outer link must stay literal: {nested}"
        );
        assert_eq!(
            nested.matches("<a ").count(),
            1,
            "exactly one anchor: {nested}"
        );
        // A link nested inside emphasis inside the text also suppresses the outer.
        let emph = h("[a **[b](/x)** c](/y)");
        assert!(!emph.contains("href=\"/y\""), "outer suppressed: {emph}");
        assert!(emph.contains("href=\"/x\""), "inner resolves: {emph}");
        // Controls that MUST still form a link: plain, emphasis-in-text, image-in-link.
        assert!(h("[text](/u)").contains("<a href=\"/u\">text</a>"));
        assert!(h("[**b** t](/u)").contains("<a href=\"/u\"><strong>b</strong> t</a>"));
        assert!(h("[![img](i.png)](page)").contains("<a href=\"page\"><img"));
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod code_span_normalize_tests {
    use super::normalize_code_span;
    use crate::{HtmlOptions, render_html};

    // CommonMark 0.31.2 section 6.1: replace line endings with spaces, then
    // strip one outer space on each side unless the result is entirely spaces.
    // Space means U+0020; tabs and Unicode whitespace remain code content.
    // https://spec.commonmark.org/0.31.2/#code-spans
    fn oracle(s: &str) -> String {
        let s = s.replace('\n', " ");
        if s.len() >= 2 && s.starts_with(' ') && s.ends_with(' ') && !s.trim_matches(' ').is_empty()
        {
            s[1..s.len() - 1].to_string()
        } else {
            s
        }
    }

    fn check(s: &str) {
        let chars: Vec<char> = s.chars().collect();
        assert_eq!(normalize_code_span(&chars), oracle(s), "input {s:?}");
    }

    #[test]
    fn normalize_code_span_distinguishes_spaces_from_literal_whitespace() {
        for (source, expected) in [
            (" \t ", "\t"),
            (" \u{00a0} ", "\u{00a0}"),
            (" \u{2003} ", "\u{2003}"),
            (" \u{2028} ", "\u{2028}"),
            ("  \t  ", " \t "),
            ("\n\t\n", "\t"),
            (" \n ", "   "),
            ("  ", "  "),
            ("\t ", "\t "),
            ("\u{00a0} \u{00a0}", "\u{00a0} \u{00a0}"),
        ] {
            assert_eq!(oracle(source), expected, "oracle input {source:?}");
            let chars: Vec<char> = source.chars().collect();
            assert_eq!(normalize_code_span(&chars), expected, "input {source:?}");
        }
    }

    #[test]
    fn normalize_code_span_matches_replace_semantics_across_all_shapes() {
        let shapes = [
            "",
            " ",
            "  ",
            "   ",
            "\n",
            "\n\n",
            " \n ",
            "\t",
            "\t \t",
            " \t ",
            "a",
            " a",
            "a ",
            " a ",
            "  a  ",
            "  a",
            "a  ",
            "a\t",
            "\ta",
            "code",
            "foo bar baz",
            "x",
            "a b c d e f",
            "a\nb",
            "a\n\nb",
            "a\n\n\nb",
            "line1\nline2\nline3",
            "\na",
            "a\n",
            "\na\n",
            " a\nb ",
            " \na ",
            " a\n ",
            " \n\n ",
            "\n a \n",
            " \n\na\n\n ",
            "\n \n \n",
            " a b ",
            "  `x`  ",
            " tab\tsep ",
            "\ta\nb\t",
            "héllo wörld",
            " aé ",
            " é ",
            "é",
            "emoji 🎉 here",
            " 🎉 ",
            "🎉\n🎉",
            "a\u{00a0}b",
            " a\u{00a0} ",
            "é\nö",
            " é\nö ",
            "  spaces  and\nnewlines  mixed  ",
        ];
        for s in shapes {
            check(s);
        }
        // Long spans and dense newline runs.
        check(&"identifier_with_a_rather_long_name_1234567890".repeat(8));
        check(&"alpha\n".repeat(64));
        check(&format!(" {} ", "content\nline".repeat(32)));

        // Exhaustive sweep over a small alphabet (letters, space, newline,
        // multibyte, tab): every string of length 0..=6 hits every shape class
        // boundary (clean / newline / strip / newline+strip / all-spaces,
        // including multibyte and tab adjacency at both strip edges).
        let alphabet = ['a', ' ', '\n', 'é', '\t'];
        let mut count = 0usize;
        for len in 0..=6usize {
            let total = alphabet.len().pow(len as u32);
            for mut idx in 0..total {
                let mut s = String::new();
                for _ in 0..len {
                    s.push(alphabet[idx % alphabet.len()]);
                    idx /= alphabet.len();
                }
                check(&s);
                count += 1;
            }
        }
        assert!(count > 15_000, "sweep size {count}");
    }

    #[test]
    fn normalize_code_span_shapes_render_end_to_end() {
        let h = |s: &str| render_html(s, &HtmlOptions::default()).unwrap_or_default();
        assert!(h("`code`").contains("<code>code</code>"));
        assert!(h("` a `").contains("<code>a</code>"));
        assert!(h("`a\nb`").contains("<code>a b</code>"));
        assert!(h("` a\nb `").contains("<code>a b</code>"));
        // Every newline becomes exactly one space, never merged with neighbors.
        // (A blank line cannot occur inside one paragraph span: the block
        // splitter ends the paragraph first — multi-newline runs are still
        // pinned by the oracle sweep above.)
        assert!(h("`a\nx\nb`").contains("<code>a x b</code>"));
        // All-space spans are preserved verbatim (strip guard needs non-blank).
        assert!(h("`   `").contains("<code>   </code>"));
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod table_row_split_tests {
    use super::{
        split_table_delimiter_alignments, split_table_row, split_table_row_cell_count,
        split_table_row_into, table_delimiter_cell_count, validated_table_delimiter_alignments,
        validated_table_delimiter_cell_count,
    };
    use crate::ast::Align;

    #[test]
    #[allow(clippy::panic)]
    fn decimal_delimiter_is_explicit_and_available_to_the_extent_prepass() {
        assert_eq!(
            validated_table_delimiter_alignments("| --- | ---. | ----. |"),
            Some(vec![Align::None, Align::Decimal, Align::Decimal])
        );
        assert_eq!(validated_table_delimiter_cell_count("---|---."), Some(2));
        for malformed in [
            "---|--.",
            "---|:---.",
            "---|---.:",
            "---|---..",
            "---|--- .",
        ] {
            assert_eq!(
                validated_table_delimiter_alignments(malformed),
                None,
                "{malformed}"
            );
        }
        let source =
            "Before\n\n| Item | Amount |\n| --- | ---. |\n| A | 12.30 |\n| | === |\n\nAfter\n";
        let parsed = crate::parse_markdown(source);
        let crate::Block::Table(table) = &parsed.blocks[1] else {
            panic!("the financial table must remain a separate block");
        };
        assert_eq!(table.align, [Align::None, Align::Decimal]);
        assert_eq!(
            table.rows.len(),
            2,
            "source rows remain available for editing"
        );
        assert_eq!(parsed.blocks.len(), 3);
    }

    #[test]
    fn plain_table_rows_keep_trimmed_cell_shape() {
        assert_eq!(
            split_table_row("| alpha | beta || delta |"),
            vec!["alpha", "beta", "", "delta"]
        );
        assert_eq!(split_table_row("alpha | beta"), vec!["alpha", "beta"]);
        assert_eq!(split_table_row("||"), vec![""]);
    }

    #[test]
    fn special_table_rows_keep_escaped_and_code_pipe_rules() {
        assert_eq!(
            split_table_row("alpha | `a|b` | c"),
            vec!["alpha", "`a|b`", "c"]
        );
        assert_eq!(
            split_table_row(r"alpha | a \| b | c"),
            vec!["alpha", r"a \| b", "c"]
        );
    }

    #[test]
    fn reusable_table_row_splitter_matches_allocating_helper_and_clears_scratch() {
        let mut scratch = vec!["stale"];
        for line in [
            "| alpha | beta || delta |",
            "alpha | `a|b` | c",
            r"alpha | a \| b | c",
            "||",
        ] {
            split_table_row_into(crate::Profile::GfmPlus, line, &mut scratch);
            assert_eq!(scratch, split_table_row(line), "row shape drifted: {line}");
        }

        split_table_row_into(crate::Profile::GfmPlus, "left | right", &mut scratch);
        assert_eq!(scratch, vec!["left", "right"]);
    }

    #[test]
    fn table_row_cell_counter_matches_allocating_splitter_shape() {
        for line in [
            "| alpha | beta || delta |",
            "alpha | beta",
            "||",
            "|",
            "",
            "alpha | `a|b` | c",
            r"alpha | a \| b | c",
            r"| `a \` | b` | c |",
            "alpha | ``a|b`` | c",
        ] {
            assert_eq!(
                split_table_row_cell_count(crate::Profile::GfmPlus, line),
                split_table_row(line).len(),
                "row cell count drifted: {line}"
            );
        }
    }

    #[test]
    fn delimiter_alignment_helper_preserves_splitter_shape() {
        fn align_from_splitter(line: &str) -> Vec<Align> {
            split_table_row(line)
                .iter()
                .map(|cell| {
                    let left = cell.starts_with(':');
                    let right = cell.ends_with(':');
                    match (left, right) {
                        (true, true) => Align::Center,
                        (true, false) => Align::Left,
                        (false, true) => Align::Right,
                        (false, false) => Align::None,
                    }
                })
                .collect()
        }

        for line in [
            "| --- | :--- | ---: | :---: |",
            "---|:---:|---:",
            "|---||---|",
        ] {
            assert_eq!(
                table_delimiter_cell_count(line),
                split_table_row(line).len()
            );
            assert_eq!(
                split_table_delimiter_alignments(line),
                align_from_splitter(line)
            );
        }
    }

    #[test]
    fn validated_delimiter_alignments_require_hyphens_and_single_edge_colons() {
        for line in [
            "| --- | :--- | ---: | :---: |",
            "---|:---:|---:",
            "| - | :- | -: | :-: |",
        ] {
            let expected_align = split_table_delimiter_alignments(line);
            assert_eq!(
                validated_table_delimiter_alignments(line),
                Some(expected_align),
                "valid delimiter shape drifted: {line}"
            );
            assert_eq!(
                validated_table_delimiter_cell_count(line),
                Some(table_delimiter_cell_count(line)),
                "valid delimiter count drifted: {line}"
            );
        }

        for line in [
            "|---||---|",
            "| ::---:: |",
            "| : |",
            "| - | : |",
            "| --- | :-x |",
            "alpha | beta",
            "| --- | ---+ |",
        ] {
            assert!(
                validated_table_delimiter_alignments(line).is_none(),
                "invalid delimiter was accepted: {line}"
            );
            assert!(
                validated_table_delimiter_cell_count(line).is_none(),
                "invalid delimiter count was accepted: {line}"
            );
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod footnote_tests {
    use super::*;

    #[test]
    fn scan_footnote_definition_extracts_id_and_content() {
        let (id, content) = scan_footnote_definition("[^1]: First note.").unwrap();
        assert_eq!(id, "1");
        assert_eq!(content, "First note.");
    }

    #[test]
    fn scan_footnote_definition_rejects_malformed() {
        assert!(scan_footnote_definition("[]: no id").is_none());
        assert!(scan_footnote_definition("[^]: empty id").is_none());
        assert!(scan_footnote_definition("[^1] no colon").is_none());
        assert!(scan_footnote_definition("[^has space]: x").is_none());
        assert!(scan_footnote_definition("plain text").is_none());
        let (id, content) = scan_footnote_definition("[^a\"b]: the note").unwrap();
        assert_eq!(id, "a\"b");
        assert_eq!(content, "the note");
        let (id, content) = scan_footnote_definition("[^a<b]: x").unwrap();
        assert_eq!(id, "a<b");
        assert_eq!(content, "x");
    }

    #[test]
    fn parse_footnote_ref_id_requires_closing_bracket() {
        let chars: Vec<char> = "1] rest".chars().collect();
        let (id, next) = parse_footnote_ref_id(&chars, 0).unwrap();
        assert_eq!(id, "1");
        assert_eq!(next, 2);
        let chars: Vec<char> = "1 no close".chars().collect();
        assert!(parse_footnote_ref_id(&chars, 0).is_none());
        let chars: Vec<char> = "] rest".chars().collect();
        assert!(parse_footnote_ref_id(&chars, 0).is_none());
        let chars: Vec<char> = "a\"b]".chars().collect();
        let (id, next) = parse_footnote_ref_id(&chars, 0).unwrap();
        assert_eq!(id, "a\"b");
        assert_eq!(next, 4);
    }

    #[test]
    fn footnote_definition_blocks_are_recognized_in_documents() {
        let doc = crate::parse_markdown("note[^1].\n\n[^1]: First note.\n");
        let defs: Vec<&Block> = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::FootnoteDefinition { .. }))
            .collect();
        assert_eq!(defs.len(), 1, "definition block present");
        assert!(matches!(doc.blocks.first(), Some(Block::Paragraph(_))));
    }

    #[test]
    fn quoted_footnote_id_is_not_stolen_as_a_link_reference() {
        // A denylist that rejected `"` made `[^a"b]: the note` a CommonMark
        // link-reference definition (`[^a"b]` label, dest `the note`) and
        // deleted the footnote from the document.
        let doc = crate::parse_markdown("see[^a\"b].\n\n[^a\"b]: the note\n");
        let refs: Vec<&str> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(inlines) => inlines.iter().find_map(|inl| match inl {
                    Inline::FootnoteRef { id } => Some(id.as_str()),
                    _ => None,
                }),
                _ => None,
            })
            .collect();
        assert_eq!(refs, ["a\"b"], "ref must parse as a footnote: {doc:?}");
        let defs: Vec<&str> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::FootnoteDefinition { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            defs,
            ["a\"b"],
            "def must not be ingested as a link ref: {doc:?}"
        );
    }

    #[test]
    fn footnote_reference_tokens_preserve_source_ranges_and_paragraph_scope() {
        let source = "[first] [guide] [fake]\n\n[^note]: [first]: /first\n\n    [guide]: /guide\n\n    ```text\n    [fake]: /fake\n    ```";
        let spans = super::destination_spans(source);
        let spans: Vec<_> = spans
            .iter()
            .map(|span| (&source[span.range.clone()], span.dest.as_str()))
            .collect();
        assert_eq!(spans, [("/first", "/first"), ("/guide", "/guide")]);
        assert!(
            super::destination_spans("ordinary paragraph\n[^n]: [ref]: /secret\n\n[ref]")
                .is_empty()
        );
    }

    #[test]
    fn nested_footnote_definitions_use_the_block_depth_bound() {
        let source = format!("{}leaf", "[^a]: ".repeat(1024));
        let mut document = crate::parse_markdown(&source);
        let mut depth = 0;
        while let Some(block) = document.blocks.pop() {
            match block {
                Block::FootnoteDefinition { blocks, .. } => {
                    depth += 1;
                    document.blocks = blocks;
                }
                Block::Paragraph(inlines) => {
                    assert!(inlines.iter().any(
                        |inline| matches!(inline, Inline::Text(text) if text.contains("leaf"))
                    ));
                }
                other => panic!("unexpected nested note content: {other:?}"),
            }
        }
        assert_eq!(depth, MAX_BLOCK_NESTING_DEPTH + 1);
    }

    #[test]
    fn nested_footnote_definitions_fit_in_a_bounded_debug_stack() {
        let handle = match std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let source = format!("{}leaf", "[^a]: ".repeat(1024));
                let mut document = crate::parse_markdown(&source);
                let mut depth = 0;
                while let Some(block) = document.blocks.pop() {
                    match block {
                        Block::FootnoteDefinition { blocks, .. } => {
                            depth += 1;
                            document.blocks = blocks;
                        }
                        Block::Paragraph(inlines) => {
                            assert!(inlines.iter().any(
                                |inline| matches!(inline, Inline::Text(text) if text.contains("leaf"))
                            ));
                        }
                        other => panic!("unexpected nested note content: {other:?}"),
                    }
                }
                assert_eq!(depth, MAX_BLOCK_NESTING_DEPTH + 1);
            }) {
            Ok(handle) => handle,
            Err(err) => panic!("spawn bounded-stack parser test thread: {err}"),
        };
        if let Err(payload) = handle.join() {
            panic!("bounded-stack nested footnote parse panicked: {payload:?}");
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod commonmark_blank_line_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::ast::{Block, Inline};

    #[test]
    fn nbsp_only_line_is_not_skipped_as_blank() {
        let doc = crate::parse_markdown("alpha\n\n\u{00A0}\n\nbeta\n");
        let paras: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(inlines) => Some(
                    inlines
                        .iter()
                        .filter_map(|inl| match inl {
                            Inline::Text(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect();
        assert!(
            paras.iter().any(|p| p.contains('\u{00A0}')),
            "NBSP-only line must remain as paragraph text, not a blank: {doc:?}"
        );
        assert_eq!(paras.len(), 3, "alpha / NBSP / beta: {doc:?}");
    }

    #[test]
    fn trailing_nbsp_does_not_make_a_thematic_break() {
        assert!(!is_thematic_break("---\u{00A0}"));
        assert!(is_thematic_break("---  "));
    }

    #[test]
    fn tab_after_list_marker_uses_tab_stop_columns() {
        // `-` at column 0, tab from column 1 → stop 4, consuming 1 delimiter space and leaving 2 spaces in rest.
        let m = list_marker("-\tfoo").expect("list marker");
        assert_eq!(m.content_indent, 2);
        assert_eq!(m.rest.as_ref(), "  foo");
        let m = list_marker("1.\tfoo").expect("ordered marker");
        assert_eq!(m.content_indent, 3);
        assert_eq!(m.rest.as_ref(), " foo");
        let m = list_marker("- foo").expect("space padding");
        assert_eq!(m.content_indent, 2);
        assert_eq!(m.rest.as_ref(), "foo");
    }

    #[test]
    fn footnote_continuation_keeps_spaces_beyond_the_four_column_indent() {
        let doc = crate::parse_markdown("[^1]: hello\n        extra\n");
        let Block::FootnoteDefinition { blocks, .. } = &doc.blocks[0] else {
            panic!("expected footnote definition: {doc:?}");
        };
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph body: {blocks:?}");
        };
        let text: String = inlines
            .iter()
            .filter_map(|inl| match inl {
                Inline::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            text.contains("    extra"),
            "8-space continuation should keep 4 spaces of content, got {text:?}"
        );
    }

    #[test]
    fn nbsp_before_bracket_is_not_a_link_reference_definition() {
        // Unicode trim_start() used to eat NBSP and treat this as `[foo]: /url`,
        // deleting the line. CommonMark indent is space/tab only.
        let doc = crate::parse_markdown("\u{00A0}[foo]: /url\n\n[foo]\n");
        let has_link = doc.blocks.iter().any(|block| match block {
            Block::Paragraph(inlines) => inlines
                .iter()
                .any(|inl| matches!(inl, Inline::Link { dest, .. } if dest == "/url")),
            _ => false,
        });
        assert!(
            !has_link,
            "NBSP-prefixed definition must not define [foo]: {doc:?}"
        );
    }

    #[test]
    fn indented_code_does_not_interrupt_a_paragraph() {
        // CommonMark: hanging indent is lazy continuation, not a new code block.
        let doc = crate::parse_markdown("Foo\n    bar\n");
        assert_eq!(doc.blocks.len(), 1, "must stay one paragraph: {doc:?}");
        let Block::Paragraph(inlines) = &doc.blocks[0] else {
            panic!("expected paragraph: {doc:?}");
        };
        let text: String = inlines
            .iter()
            .map(|inl| match inl {
                Inline::Text(t) => t.as_str(),
                Inline::SoftBreak | Inline::HardBreak => " ",
                _ => "",
            })
            .collect();
        assert!(
            text.contains("Foo") && text.contains("bar"),
            "both lines must remain paragraph text: {text:?}"
        );

        let code = crate::parse_markdown("    foo\nbar\n");
        assert!(
            matches!(code.blocks.first(), Some(Block::CodeBlock { .. })),
            "indented code at a block boundary is still a code block: {code:?}"
        );
        assert!(
            matches!(code.blocks.get(1), Some(Block::Paragraph(_))),
            "the unindented line after a boundary code block is a paragraph: {code:?}"
        );
    }

    #[test]
    fn empty_list_item_does_not_interrupt_a_paragraph() {
        // `Foo` then `-` is a setext heading, so use `*` / `1.` for empty items.
        let doc = crate::parse_markdown("Foo\n*\n\nbar\n");
        let lists = doc
            .blocks
            .iter()
            .filter(|block| matches!(block, Block::List(_)))
            .count();
        assert_eq!(lists, 0, "an empty bullet must not interrupt: {doc:?}");
        assert!(
            matches!(doc.blocks.first(), Some(Block::Paragraph(_))),
            "Foo/* stay a paragraph: {doc:?}"
        );

        let ordered = crate::parse_markdown("Foo\n1.\n\nbar\n");
        assert_eq!(
            ordered
                .blocks
                .iter()
                .filter(|block| matches!(block, Block::List(_)))
                .count(),
            0,
            "an empty ordered item must not interrupt: {ordered:?}"
        );

        let interrupted = crate::parse_markdown("Foo\n* bar\n");
        assert!(
            matches!(interrupted.blocks.get(1), Some(Block::List(_))),
            "a bullet with content still interrupts: {interrupted:?}"
        );

        let empty_at_boundary = crate::parse_markdown("*\n\nbar\n");
        assert!(
            matches!(empty_at_boundary.blocks.first(), Some(Block::List(_))),
            "an empty bullet at a block boundary is still a list: {empty_at_boundary:?}"
        );
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod trim_byte_class_tests {
    use super::{trim_end_unicode_ws, trim_space_tab, trim_start_unicode_ws, trim_unicode_ws};

    fn oracle_start(s: &str) -> &str {
        s.trim_start_matches(char::is_whitespace)
    }

    fn oracle_end(s: &str) -> &str {
        s.trim_end_matches(char::is_whitespace)
    }

    fn oracle_full(s: &str) -> &str {
        s.trim_matches(char::is_whitespace)
    }

    fn oracle_space_tab(s: &str) -> &str {
        s.trim_matches(|ch| ch == ' ' || ch == '\t')
    }

    /// All four byte-class trims must agree with their std char-pattern
    /// equivalents on every input, byte for byte.
    fn check_all(s: &str) {
        assert_eq!(trim_start_unicode_ws(s), oracle_start(s), "start: {s:?}");
        assert_eq!(trim_end_unicode_ws(s), oracle_end(s), "end: {s:?}");
        assert_eq!(trim_unicode_ws(s), oracle_full(s), "full: {s:?}");
        assert_eq!(trim_space_tab(s), oracle_space_tab(s), "space/tab: {s:?}");
    }

    /// Exhaustive over every scalar value: each codepoint solo and at each edge
    /// of a string. This is the classification boundary — every codepoint that
    /// std trims must be trimmed, and every codepoint it keeps must be kept,
    /// including multi-byte chars whose UTF-8 bytes could confuse a byte-level
    /// scanner (lead/continuation lookalikes, U+200B, U+FEFF, 4-byte chars).
    #[test]
    fn byte_class_trims_match_std_for_every_codepoint() {
        let mut buf = String::with_capacity(8);
        for cp in 0u32..=0x10FFFFu32 {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            buf.clear();
            buf.push(c);
            check_all(&buf);
            buf.push('x');
            check_all(&buf);
            buf.insert(0, 'x');
            check_all(&buf);
        }
    }

    /// The complete Unicode White_Space set cross every edge mix: runs of each
    /// whitespace char (mixed with space/tab), interior anchors that are ASCII,
    /// 2/3/4-byte, delimiter-shaped, and control bytes.
    #[test]
    fn byte_class_trims_match_std_on_whitespace_edge_matrix() {
        let ws: Vec<char> = (0u32..=0x10FFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| c.is_whitespace())
            .collect();
        // Unicode White_Space has exactly 25 codepoints; if this ever changes,
        // the byte-level helper set must be regenerated to match.
        assert_eq!(ws.len(), 25, "White_Space set size changed");

        let anchors = [
            'x', '$', '|', ':', '-', '#', '>', '*', '\u{7f}', 'é', 'あ', '😀', '\u{80}', '\u{a1}',
            '\u{200b}', '\u{feff}', '\u{3fff}',
        ];
        let runs: [String; 3] = [String::new(), " ".to_string(), "  \t".to_string()];
        for &w in &ws {
            let wstr = w.to_string();
            let double: String = std::iter::repeat_n(w, 2).collect();
            let mixed: String = format!(" {w}\t");
            for left in [&runs[0], &runs[1], &runs[2], &wstr, &double, &mixed] {
                for right in [&runs[0], &runs[1], &runs[2], &wstr, &double, &mixed] {
                    for anchor in anchors {
                        let s = format!("{left}{anchor}{right}");
                        check_all(&s);
                        // Whitespace-only strings and anchors sandwiched
                        // between whitespace runs.
                        check_all(&format!("{left}{right}"));
                        check_all(&format!("{left}{anchor}{right}{anchor}"));
                    }
                }
            }
        }
    }

    /// Deterministic fuzz over a hostile alphabet: every whitespace char,
    /// lookalike non-whitespace (U+200B, U+FEFF, U+0084, U+008B), multi-byte
    /// anchors, delimiters, and control bytes.
    #[test]
    fn byte_class_trims_match_std_on_fuzz() {
        let alphabet: Vec<char> = (0u32..=0x10FFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| c.is_whitespace())
            .chain([
                'x',
                '$',
                '|',
                ':',
                '-',
                '\\',
                '`',
                '\u{0}',
                '\u{7f}',
                'é',
                'あ',
                '😀',
                '\u{84}',
                '\u{8b}',
                '\u{200b}',
                '\u{feff}',
                '\u{1f600}',
                '中',
            ])
            .collect();
        let mut state = 0x243F6A8885A308D3u64;
        let mut buf = String::with_capacity(48);
        for _ in 0..40_000 {
            // xorshift64* keeps this deterministic and platform-independent.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let len = ((state >> 33) % 24) as usize;
            buf.clear();
            for _ in 0..len {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let idx = ((state >> 33) % alphabet.len() as u64) as usize;
                buf.push(alphabet[idx]);
            }
            check_all(&buf);
        }
    }

    /// The call-site shapes the helpers replaced: padded table cells, math
    /// lines, fence info strings — with Unicode whitespace at the edges.
    #[test]
    fn byte_class_trims_match_std_on_call_site_shapes() {
        let shapes = [
            "| a | b |",
            "|  a\u{00a0} | \u{3000}b |",
            "| \u{2028}x\u{2029} | y\u{1680} |",
            "$$ x = 1 $$",
            "\u{205f}$$x$$\u{a0}",
            "  \t```rust  ",
            "~~~\u{85}info\u{85}~~~",
            "a\u{2000}\u{2001}\u{2002}b",
            "\u{85}\u{a0}\u{1680}\u{2000}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}",
            "",
            " ",
            "\u{0}",
            "x",
            "\u{feff}x\u{200b}",
        ];
        for shape in shapes {
            check_all(shape);
        }
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
mod list_work_tests {
    use super::{Block, LIST_MARKER_PROBES, parse_document};

    #[test]
    fn blank_rich_list_collection_has_linear_marker_work() {
        for paragraphs in [256, 2_048] {
            for with_reference_pass in [false, true] {
                let mut source = if with_reference_pass {
                    String::from("[target]: /destination\n\n- start\n")
                } else {
                    String::from("- start\n")
                };
                source.push_str(&"\n  paragraph\n".repeat(paragraphs));
                LIST_MARKER_PROBES.with(|count| count.set(0));
                let document = parse_document(&source);
                let probes = LIST_MARKER_PROBES.with(std::cell::Cell::get);
                assert!(
                    probes <= 128 * (paragraphs + 1),
                    "list marker work exceeded a linear envelope: {paragraphs} paragraphs, \
                     {probes} probes, reference pass={with_reference_pass}"
                );
                assert_eq!(document.blocks.len(), 1);
                let Block::List(list) = &document.blocks[0] else {
                    unreachable!("expected one list");
                };
                assert!(!list.tight);
                assert_eq!(list.items.len(), 1);
                assert_eq!(list.items[0].blocks.len(), paragraphs + 1);
            }
        }
    }
}
