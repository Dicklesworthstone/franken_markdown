//! Synchronous-resumable, AST-backed flow display engine (FCB-074.A).
//!
//! The shared Markdown parser runs once, on the first step. It resolves the
//! entire document (including forward references); subsequent steps advance a
//! source-line frontier and emit complete display blocks. Parsing itself is not
//! incremental. Both source-line consumption and block emission are bounded by
//! `batch_size`, so a large container cannot emit all of its children in one step.
//!
//! The engine performs no ambient I/O. Asset requests are data for a host to
//! authorize and resolve. Source spans are truthful enclosing top-level AST spans,
//! not invented exact inline locations. Default resource limits are enforced;
//! `try_with_limits` lets hosts choose stricter ingress and asset budgets.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::fmt;

use crate::ast::{Align, Block, Inline, ListItem};
use crate::display::{
    AccessibleReadingNode, AccessibleReadingRole, DisplayImage, DisplayItem, DisplayList,
    DisplayRect, DisplaySemanticAnchor, DisplayTextRun, DisplayVectorPath, VectorShapeType,
};
use crate::html::slug_inlines;
use crate::span::SourceSpan;

mod footnotes;
mod inline;
mod limits;
mod lists;
mod normalize;
mod table_spans;
use inline::emit_inlines;
pub use inline::{FlowInlineRun, FlowInlineStyle, FlowMathStyle, active_link_target};
pub use lists::FlowListItem;
mod reflow;
pub use limits::FlowDisplayLimits;
use limits::Projection;
pub use reflow::{FlowLayoutError, FlowLayoutOptions, FlowShapingContext, FlowTextRole};

/// Strongly-typed identifier for an external asset request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AssetRequestId(pub u64);

impl fmt::Display for AssetRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "asset-req-{}", self.0)
    }
}

/// An unresolved image and its conservative layout estimate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnresolvedAsset {
    pub id: AssetRequestId,
    pub kind: &'static str,
    pub reference: String,
    /// Start of the enclosing source block, not an exact inline syntax offset.
    pub source_offset: usize,
    pub generation: u64,
    pub estimated_width: u32,
    pub estimated_height: u32,
    pub alt_text: String,
}

/// A host-authorized asset request; the renderer never fetches the URL itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetRequest {
    pub id: AssetRequestId,
    pub kind: &'static str,
    pub url: String,
    /// Start of the enclosing source block. See `source_span_for_block`.
    pub source_offset: usize,
    pub generation: u64,
    pub estimated_width: u32,
    pub estimated_height: u32,
    pub alt_text: String,
}

impl From<&UnresolvedAsset> for AssetRequest {
    fn from(asset: &UnresolvedAsset) -> Self {
        Self {
            id: asset.id,
            kind: asset.kind,
            url: asset.reference.clone(),
            source_offset: asset.source_offset,
            generation: asset.generation,
            estimated_width: asset.estimated_width,
            estimated_height: asset.estimated_height,
            alt_text: asset.alt_text.clone(),
        }
    }
}

/// Dimensions and optional payload supplied by the host for one generation.
#[derive(Clone, Debug, PartialEq)]
pub struct AssetResult {
    pub request_id: AssetRequestId,
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub bytes: Option<Vec<u8>>,
}

/// An immutable semantic output block. Inline Markdown delimiters are already
/// interpreted by the shared parser. Code and diagram fences retain literal
/// source; supported diagrams and display math use their shared engines during
/// shaped layout while keeping that source available for reading and Copy.
#[derive(Clone, Debug, PartialEq)]
pub enum DisplayBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        text: String,
    },
    CodeBlock {
        language: Option<String>,
        source: String,
    },
    MathBlock {
        source: String,
    },
    ListItem {
        ordered: bool,
        text: String,
    },
    Quote {
        text: String,
    },
    Rule,
    TableHeader {
        cells: Vec<String>,
    },
    TableRow {
        cells: Vec<String>,
    },
    UnresolvedAsset(UnresolvedAsset),
}

impl DisplayBlock {
    fn is_empty_definition(&self, meta: &BlockMeta) -> bool {
        meta.definition_part.is_some()
            && matches!(self, Self::Paragraph { text } if text.is_empty())
    }

    /// Base slug using the HTML renderer's rules. A document's emitted anchors
    /// additionally disambiguate collisions, including literal suffixed headings.
    #[must_use]
    pub fn slug(&self) -> Option<String> {
        match self {
            Self::Heading { text, .. } => {
                let slug = slug_inlines(&[Inline::Text(text.clone())]);
                Some(if slug.is_empty() {
                    "section".to_owned()
                } else {
                    slug
                })
            }
            _ => None,
        }
    }
}

/// One bounded emission step. An empty `blocks` vector with `has_more = true`
/// means progress was made toward the end of an unfinished AST block.
#[derive(Clone, Debug, PartialEq)]
pub struct StepResult {
    pub blocks: Vec<DisplayBlock>,
    pub unresolved_assets: Vec<AssetRequest>,
    pub has_more: bool,
    pub total_blocks: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FlowDisplayError {
    BudgetExceeded(String),
    AlreadyFinished,
    CorruptCheckpoint,
    StaleAssetGeneration { expected: u64, actual: u64 },
    UnknownAssetRequest(AssetRequestId),
    InvalidSourceSpan(SourceSpan),
    InvalidAssetDimensions { width: u32, height: u32 },
}

impl fmt::Display for FlowDisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BudgetExceeded(msg) => write!(f, "flow display budget exceeded: {msg}"),
            Self::AlreadyFinished => write!(f, "flow display engine already finished"),
            Self::CorruptCheckpoint => write!(f, "corrupt flow display checkpoint"),
            Self::StaleAssetGeneration { expected, actual } => {
                write!(
                    f,
                    "stale asset generation: expected {expected}, actual {actual}"
                )
            }
            Self::UnknownAssetRequest(id) => write!(f, "unknown asset request ID: {id}"),
            Self::InvalidSourceSpan(span) => {
                write!(f, "invalid AST source span [{}, {})", span.start, span.end)
            }
            Self::InvalidAssetDimensions { width, height } => write!(
                f,
                "invalid or over-limit asset dimensions: {width}x{height}"
            ),
        }
    }
}

impl std::error::Error for FlowDisplayError {}

#[derive(Clone, Debug)]
struct SourceLine {
    start_offset: usize,
    end_offset: usize,
}

/// One authored term or description can emit multiple blocks (such as two figures).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DefinitionPart {
    pub list_id: u64,
    pub part_index: usize,
    pub is_term: bool,
}

#[derive(Clone, Debug, Default)]
struct BlockMeta {
    span: SourceSpan,
    heading_id: Option<String>,
    heading_alias: Option<String>,
    list_depth: u16,
    // One shared immutable allocation per AST item, not a path copy per output.
    list_path: std::sync::Arc<[FlowListItem]>,
    quote_depth: u16,
    definition_part: Option<DefinitionPart>,
    marker: Option<String>,
    ordered: bool,
    task: Option<bool>,
    inline_runs: Vec<FlowInlineRun>,
    inline_images: Vec<inline::FlowInlineImage>,
    cell_runs: Vec<Vec<FlowInlineRun>>,
    cell_images: Vec<Vec<inline::FlowInlineImage>>,
    // An original HTML image erased by code/pre lowering still owns an
    // authorized publication request, without inventing paint or reading text.
    publication_only: bool,
    // One allocation per parsed table, shared by its header and all body rows.
    table_alignments: std::sync::Arc<[Align]>,
    // Empty means an ordinary rectangular row; zero marks a covered slot.
    // Origins retain their physical column count for both layout paths.
    table_col_spans: Vec<usize>,
    // Full vertical extent at each origin; zero marks a covered source slot.
    table_row_spans: Vec<usize>,
    // Shared table policy is known even before its first vertical origin emits.
    table_has_row_spans: bool,
    // Opt-in table presentation remains attached to real source rows.
    table_footing: Vec<crate::table_format::FootingRule>,
    // Numeric boundary resolved from the source AST before note projection.
    // Citation labels remain part of the rendered cell and its measured width.
    table_decimal_anchors: Vec<Option<usize>>,
    table_source_row: Option<usize>,
    image_link: Option<std::sync::Arc<str>>,
    // Inline images and images retained only for publication share the same
    // occurrence-specific ownership before publishing the original source.
    publication_assets: Vec<UnresolvedAsset>,
}

#[derive(Debug)]
struct PreparedBlock {
    block: DisplayBlock,
    meta: BlockMeta,
}

/// Resumable display emission over the same AST used by HTML and PDF.
///
/// Initialization parses the whole source once. `step` then consumes at most
/// `batch_size` source lines and emits at most `batch_size` completed display
/// blocks. A nested container may require additional steps after source EOF.
/// Resume changes neither block identity nor asset IDs nor heading anchors.
/// Footnotes use linked `[n]` citations and level-six note sections after the
/// body, preserving rich blocks and source spans. They are not page-bottom
/// notes or typographically shaped superscript markers.
#[derive(Debug)]
pub struct ResumableFlowDisplay {
    source: String,
    profile: Option<crate::Profile>,
    smart_punctuation: bool,
    lines: VecDeque<SourceLine>,
    current_line: usize,
    source_frontier: usize,
    prepared: Option<VecDeque<PreparedBlock>>,
    blocks: Vec<DisplayBlock>,
    metadata: Vec<BlockMeta>,
    // Reading position at each invisible publication-asset block. This sparse
    // index keeps random reading pages independent of the number of prior rows.
    publication_only_offsets: Vec<usize>,
    pending_assets: Vec<AssetRequest>,
    resolved_assets: Vec<AssetResult>,
    finished: bool,
    batch_size: usize,
    generation: u64,
    limits: FlowDisplayLimits,
    initial_error: Option<FlowDisplayError>,
    retained_asset_bytes: usize,
}

impl ResumableFlowDisplay {
    #[must_use]
    pub fn new(source: &str, batch_size: usize) -> Self {
        Self::with_generation(source, batch_size, 1)
    }

    /// Use default admission limits. An oversized document is not retained;
    /// `step` returns its admission error. Use `try_with_limits` to receive
    /// ingress errors immediately, before constructing an engine.
    #[must_use]
    pub fn with_generation(source: &str, batch_size: usize, generation: u64) -> Self {
        let limits = FlowDisplayLimits::default();
        match Self::try_with_limits(source, batch_size, generation, limits) {
            Ok(engine) => engine,
            Err(error) => {
                let mut engine = Self::empty(batch_size, generation, limits);
                engine.initial_error = Some(error);
                engine
            }
        }
    }

    fn empty(batch_size: usize, generation: u64, limits: FlowDisplayLimits) -> Self {
        Self {
            source: String::new(),
            profile: None,
            smart_punctuation: false,
            lines: VecDeque::new(),
            current_line: 0,
            source_frontier: 0,
            prepared: None,
            blocks: Vec::new(),
            metadata: Vec::new(),
            publication_only_offsets: Vec::new(),
            pending_assets: Vec::new(),
            resolved_assets: Vec::new(),
            finished: false,
            batch_size: batch_size.max(1),
            generation,
            limits,
            initial_error: None,
            retained_asset_bytes: 0,
        }
    }

    /// Retained source, or an empty string when default ingress was rejected.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Immutable authoring grammar. `None` retains the legacy extension-enabled grammar.
    #[must_use]
    pub const fn profile(&self) -> Option<crate::Profile> {
        self.profile
    }

    /// Immutable source-aware typography policy. Original source bytes stay intact.
    #[must_use]
    pub const fn smart_punctuation(&self) -> bool {
        self.smart_punctuation
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[must_use]
    pub const fn batch_size(&self) -> usize {
        self.batch_size
    }

    #[must_use]
    pub fn unresolved_assets(&self) -> &[AssetRequest] {
        &self.pending_assets
    }

    #[must_use]
    pub fn resolved_assets(&self) -> &[AssetResult] {
        &self.resolved_assets
    }

    #[must_use]
    pub fn blocks(&self) -> &[DisplayBlock] {
        &self.blocks
    }

    /// Every emitted image occurrence, including inline images and images
    /// retained only for publication. Occurrences retain their identities after
    /// resolution. The accompanying span is the enclosing source block, not an
    /// invented exact position within a heading, table cell, or HTML fragment.
    pub fn asset_occurrences(&self) -> impl Iterator<Item = (&UnresolvedAsset, SourceSpan)> {
        self.blocks
            .iter()
            .zip(&self.metadata)
            .flat_map(|(block, meta)| {
                let painted = match block {
                    DisplayBlock::UnresolvedAsset(asset) => Some(asset),
                    _ => None,
                };
                meta.publication_assets
                    .iter()
                    .chain(painted)
                    .map(move |asset| (asset, meta.span))
            })
    }

    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Truthful enclosing top-level AST range. Nested children can share a
    /// range; this must not be presented as an exact inline selection mapping.
    #[must_use]
    pub fn source_span_for_block(&self, index: usize) -> Option<SourceSpan> {
        self.metadata.get(index).map(|meta| meta.span)
    }

    pub(crate) fn reading_block_count(&self) -> usize {
        self.blocks.len() - self.publication_only_offsets.len()
    }

    pub(crate) fn block_index_for_reading_node(&self, index: usize) -> usize {
        index
            + self
                .publication_only_offsets
                .partition_point(|offset| *offset <= index)
    }

    pub(crate) fn definition_part_for_block(&self, index: usize) -> Option<DefinitionPart> {
        self.metadata.get(index)?.definition_part
    }

    /// Parsed GFM column alignment for an emitted table header or body row.
    /// Other blocks and out-of-range indices return `None`. The slice is shared
    /// by all rows of one table; it is not inferred from rendered text or geometry.
    #[must_use]
    pub fn table_alignments_for_block(&self, index: usize) -> Option<&[Align]> {
        match self.blocks.get(index)? {
            DisplayBlock::TableHeader { .. } | DisplayBlock::TableRow { .. } => self
                .metadata
                .get(index)
                .map(|meta| meta.table_alignments.as_ref()),
            _ => None,
        }
    }

    /// Reflow the same document in a new generation. Invalidate previous asset
    /// payloads and reissue all produced requests with stable request IDs.
    pub fn set_generation(&mut self, generation: u64) {
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        self.resolved_assets.clear();
        self.retained_asset_bytes = 0;
        self.pending_assets.clear();
        for (block, meta) in self.blocks.iter_mut().zip(&mut self.metadata) {
            let painted = match block {
                DisplayBlock::UnresolvedAsset(asset) => Some(asset),
                _ => None,
            };
            for asset in meta.publication_assets.iter_mut().chain(painted) {
                asset.generation = generation;
                self.pending_assets.push(AssetRequest::from(&*asset));
            }
        }
    }

    #[must_use]
    pub fn is_asset_resolved(&self, id: AssetRequestId) -> bool {
        self.resolved_assets
            .iter()
            .any(|result| result.request_id == id && result.generation == self.generation)
    }

    pub fn provide_asset(&mut self, result: AssetResult) -> Result<(), FlowDisplayError> {
        if result.generation != self.generation {
            return Err(FlowDisplayError::StaleAssetGeneration {
                expected: self.generation,
                actual: result.generation,
            });
        }
        let index = self
            .pending_assets
            .iter()
            .position(|request| request.id == result.request_id)
            .ok_or(FlowDisplayError::UnknownAssetRequest(result.request_id))?;
        let retained = self
            .limits
            .check_asset(&result, self.retained_asset_bytes)?;
        self.pending_assets.remove(index);
        self.resolved_assets.push(result);
        self.retained_asset_bytes = retained;
        Ok(())
    }

    /// Advance the source frontier and emit completed blocks. The first call
    /// runs the shared whole-document parser; no per-line Markdown parser exists.
    pub fn step(&mut self) -> Result<Option<StepResult>, FlowDisplayError> {
        if let Some(error) = &self.initial_error {
            return Err(error.clone());
        }
        if self.finished {
            return Ok(None);
        }
        if self.prepared.is_none() {
            match prepare_document(
                &self.source,
                &self.limits,
                self.profile,
                self.smart_punctuation,
            ) {
                Ok(prepared) => self.prepared = Some(prepared),
                Err(error) => {
                    // Publish nothing and do not repeat an expensive failed
                    // preparation on the next step.
                    self.initial_error = Some(error.clone());
                    return Err(error);
                }
            }
        }
        for _ in 0..self.batch_size {
            let Some(line) = self.lines.pop_front() else {
                break;
            };
            debug_assert_eq!(line.start_offset, self.source_frontier);
            self.source_frontier = line.end_offset;
            self.current_line += 1;
        }
        let mut blocks = Vec::new();
        let mut requests = Vec::new();
        if let Some(prepared) = self.prepared.as_mut() {
            while blocks.len() < self.batch_size {
                let ready = prepared
                    .front()
                    .is_some_and(|item| item.meta.span.end <= self.source_frontier);
                if !ready {
                    break;
                }
                let Some(mut item) = prepared.pop_front() else {
                    break;
                };
                let painted = match &mut item.block {
                    DisplayBlock::UnresolvedAsset(asset) => Some(asset),
                    _ => None,
                };
                for asset in item.meta.publication_assets.iter_mut().chain(painted) {
                    // Preparation may precede a generation change. Never issue
                    // an old-generation request when its block finally appears.
                    asset.generation = self.generation;
                    let request = AssetRequest::from(&*asset);
                    self.pending_assets.push(request.clone());
                    requests.push(request);
                }
                if item.meta.publication_only {
                    let visible = self.blocks.len() - self.publication_only_offsets.len();
                    self.publication_only_offsets.push(visible);
                }
                self.metadata.push(item.meta);
                self.blocks.push(item.block.clone());
                blocks.push(item.block);
            }
            self.finished = self.lines.is_empty() && prepared.is_empty();
        }
        if blocks.is_empty() && self.finished {
            return Ok(None);
        }
        Ok(Some(StepResult {
            blocks,
            unresolved_assets: requests,
            has_more: !self.finished,
            total_blocks: self.blocks.len(),
        }))
    }

    /// Finish processing and return only the blocks emitted by this call.
    pub fn process_all(&mut self) -> Result<Vec<DisplayBlock>, FlowDisplayError> {
        let mut blocks = Vec::new();
        while let Some(step) = self.step()? {
            blocks.extend(step.blocks);
        }
        Ok(blocks)
    }

    /// Produce an immutable, renderer-neutral display list at the default width.
    /// Ordinary text uses logical estimates here, not PDF-quality glyph shaping.
    /// Display mathematics uses the same real outlines as shaped Flow output.
    #[must_use]
    pub fn to_display_list(&self) -> DisplayList {
        let mut list = DisplayList::new();
        let math = reflow::math::MathRenderer::default();
        let images = reflow::inline_images::Sources::new(self);
        let mut math_commands = 0usize;
        let mut math_bytes = 0usize;
        let math_byte_limit = FlowLayoutOptions::default().max_total_shape_bytes;
        let mut y = 0.0;
        let mut table_heights = Vec::new();
        let mut table_row = 0;
        let resolved: HashMap<_, _> = self
            .resolved_assets
            .iter()
            .filter(|result| result.generation == self.generation)
            .map(|result| (result.request_id, result))
            .collect();
        for (block_index, (block, meta)) in self.blocks.iter().zip(&self.metadata).enumerate() {
            if meta.publication_only {
                continue;
            }
            let x = f32::from(meta.list_depth) * 20.0 + f32::from(meta.quote_depth) * 16.0;
            let width = (800.0 - x).max(1.0);
            let span = meta.span;
            if !matches!(block, DisplayBlock::TableRow { .. }) {
                table_heights.clear();
                table_row = 0;
            }
            if block.is_empty_definition(meta) {
                push_reading(
                    &mut list,
                    AccessibleReadingRole::Paragraph,
                    "",
                    DisplayRect::new(x, y, 0.0, 0.0),
                    span,
                );
                continue;
            }
            match block {
                DisplayBlock::Heading { level, text } => {
                    let size = match level {
                        1 => 28.0,
                        2 => 22.0,
                        3 => 18.0,
                        _ => 16.0,
                    };
                    let estimated = images.estimate_text(
                        text,
                        &meta.inline_images,
                        x,
                        y,
                        width,
                        size,
                        size * 1.5,
                        "heading",
                        span,
                    );
                    let bounds = DisplayRect::new(
                        x,
                        y,
                        width,
                        estimated
                            .as_ref()
                            .map_or(size * 1.5, |content| content.height),
                    );
                    if let Some(content) = estimated {
                        content.paint(&mut list);
                    } else {
                        push_text(&mut list, text, bounds, size, "heading", span);
                    }
                    if let Some(id) = &meta.heading_id {
                        list.push_item(DisplayItem::Anchor(DisplaySemanticAnchor {
                            bounds,
                            anchor_id: id.clone(),
                            is_heading: true,
                            level: *level,
                            source_span: span,
                        }));
                    }
                    push_reading(
                        &mut list,
                        AccessibleReadingRole::Heading { level: *level },
                        text,
                        bounds,
                        span,
                    );
                    y += bounds.height + 10.0;
                }
                DisplayBlock::Paragraph { text }
                | DisplayBlock::ListItem { text, .. }
                | DisplayBlock::Quote { text } => {
                    let estimated = images.estimate_text(
                        text,
                        &meta.inline_images,
                        x,
                        y,
                        width,
                        14.0,
                        20.0,
                        "text",
                        span,
                    );
                    let bounds = DisplayRect::new(
                        x,
                        y,
                        width,
                        estimated
                            .as_ref()
                            .map_or(text.lines().count().max(1) as f32 * 20.0, |content| {
                                content.height
                            }),
                    );
                    if meta.quote_depth > 0 {
                        push_vector(
                            &mut list,
                            DisplayRect::new(x - 12.0, y, 4.0, bounds.height),
                            VectorShapeType::CalloutAccentBar,
                            "accent",
                            span,
                        );
                    }
                    if let Some(marker) = &meta.marker {
                        let marker_bounds = DisplayRect::new((x - 20.0).max(0.0), y, 18.0, 20.0);
                        if let Some(checked) = meta.task {
                            push_vector(
                                &mut list,
                                marker_bounds,
                                VectorShapeType::CheckboxOutline,
                                "border",
                                span,
                            );
                            if checked {
                                push_vector(
                                    &mut list,
                                    marker_bounds,
                                    VectorShapeType::CheckboxCheck,
                                    "accent",
                                    span,
                                );
                            }
                        } else {
                            push_text(&mut list, marker, marker_bounds, 14.0, "text", span);
                        }
                    }
                    if let Some(content) = estimated {
                        content.paint(&mut list);
                    } else {
                        push_text(&mut list, text, bounds, 14.0, "text", span);
                    }
                    let role = match block {
                        DisplayBlock::ListItem { .. } => AccessibleReadingRole::ListItem,
                        DisplayBlock::Quote { .. } => AccessibleReadingRole::BlockQuote,
                        _ => AccessibleReadingRole::Paragraph,
                    };
                    let reading_text = match meta.task {
                        Some(true) => format!("[x] {text}"),
                        Some(false) => format!("[ ] {text}"),
                        None => text.clone(),
                    };
                    push_reading(&mut list, role, &reading_text, bounds, span);
                    y += bounds.height + if meta.list_depth > 0 { 4.0 } else { 8.0 };
                }
                DisplayBlock::CodeBlock { source, .. } => {
                    let bounds =
                        DisplayRect::new(x, y, width, source.lines().count().max(1) as f32 * 20.0);
                    push_text(&mut list, source, bounds, 13.0, "code", span);
                    push_reading(
                        &mut list,
                        AccessibleReadingRole::CodeBlock,
                        source,
                        bounds,
                        span,
                    );
                    y += bounds.height + 12.0;
                }
                DisplayBlock::MathBlock { source } => {
                    use reflow::math::{COMMAND_BYTES, MathFailure, fallback_explanation};
                    // This compatibility API has no error return. Its fixed
                    // math budget therefore uses the same visible source
                    // fallback as an unsupported formula.
                    math_bytes = math_bytes.saturating_add(source.len());
                    let remaining_commands = crate::display::MAX_DISPLAY_TOTAL_PATH_COMMANDS
                        .saturating_sub(math_commands);
                    let command_limit = remaining_commands
                        .min(math_byte_limit.saturating_sub(math_bytes) / COMMAND_BYTES);
                    let result = if math_bytes > math_byte_limit {
                        Err(MathFailure::Budget)
                    } else {
                        math.typeset(source, command_limit, width, 14.0)
                            .and_then(|formula| {
                                formula
                                    .place(x, y, width, 14.0, span)
                                    .map_err(MathFailure::Fallback)
                            })
                    };
                    let bounds = match result {
                        Ok(formula) => {
                            math_commands += formula.commands;
                            math_bytes += formula.commands * COMMAND_BYTES;
                            list.include_layout_bounds(formula.bounds);
                            for path in formula.paths {
                                list.push_item(DisplayItem::Path(path));
                            }
                            formula.bounds
                        }
                        Err(failure) => {
                            let reason = match failure {
                                MathFailure::Fallback(reason) => reason,
                                MathFailure::Budget => "math output budget exceeded".to_owned(),
                            };
                            let explanation = fallback_explanation(&reason);
                            push_text(
                                &mut list,
                                &explanation,
                                DisplayRect::new(x, y, width, 20.0),
                                14.0,
                                "muted",
                                span,
                            );
                            let source_height = source.lines().count().max(1) as f32 * 20.0;
                            push_text(
                                &mut list,
                                source,
                                DisplayRect::new(x, y + 20.0, width, source_height),
                                13.0,
                                "code",
                                span,
                            );
                            DisplayRect::new(x, y, width, 20.0 + source_height)
                        }
                    };
                    if meta.quote_depth > 0 {
                        push_vector(
                            &mut list,
                            DisplayRect::new(x - 12.0, y, 4.0, bounds.height),
                            VectorShapeType::CalloutAccentBar,
                            "accent",
                            span,
                        );
                    }
                    push_reading(&mut list, AccessibleReadingRole::Math, source, bounds, span);
                    y += bounds.height + 12.0;
                }
                DisplayBlock::Rule => {
                    let bounds = DisplayRect::new(x, y, width, 2.0);
                    push_vector(
                        &mut list,
                        bounds,
                        VectorShapeType::HorizontalRule,
                        "border",
                        span,
                    );
                    push_reading(
                        &mut list,
                        AccessibleReadingRole::ThematicBreak,
                        "",
                        bounds,
                        span,
                    );
                    y += 16.0;
                }
                DisplayBlock::TableHeader { cells } | DisplayBlock::TableRow { cells } => {
                    let header = matches!(block, DisplayBlock::TableHeader { .. });
                    if meta.table_has_row_spans && table_heights.is_empty() {
                        table_heights = table_spans::estimated_row_heights(
                            self.table_rows(block_index),
                            width,
                            &images,
                        );
                    }
                    let cell_width = width / cells.len().max(1) as f32;
                    let role = if header { "heading" } else { "text" };
                    let estimated_cells: Vec<_> = cells
                        .iter()
                        .enumerate()
                        .map(|(index, cell)| {
                            let span_columns = meta.cell_column_span(index);
                            if span_columns == 0 {
                                return None;
                            }
                            images.estimate_text(
                                cell,
                                meta.cell_images.get(index).map_or(&[], Vec::as_slice),
                                x + index as f32 * cell_width,
                                y,
                                cell_width * span_columns as f32,
                                14.0,
                                20.0,
                                role,
                                span,
                            )
                        })
                        .collect();
                    let row_height = table_heights.get(table_row).copied().unwrap_or_else(|| {
                        estimated_cells
                            .iter()
                            .filter_map(|content| content.as_ref().map(|content| content.height))
                            .fold(20.0_f32, f32::max)
                    });
                    let bounds = DisplayRect::new(x, y, width, row_height);
                    if !meta.table_has_row_spans {
                        push_vector(
                            &mut list,
                            bounds,
                            VectorShapeType::TableBorder,
                            "table-border",
                            span,
                        );
                    }
                    let mut children = Vec::new();
                    for ((index, cell), estimated) in cells.iter().enumerate().zip(estimated_cells)
                    {
                        let span_columns = meta.cell_column_span(index);
                        if span_columns == 0 {
                            continue;
                        }
                        let cell_x = x + index as f32 * cell_width;
                        let merged_width = cell_width * span_columns as f32;
                        let cell_height = if meta.table_has_row_spans {
                            table_heights[table_row..table_row + meta.cell_row_span(index)]
                                .iter()
                                .sum()
                        } else {
                            row_height
                        };
                        let cell_bounds = DisplayRect::new(cell_x, y, merged_width, cell_height);
                        if meta.table_has_row_spans {
                            push_vector(
                                &mut list,
                                cell_bounds,
                                VectorShapeType::TableBorder,
                                "table-border",
                                span,
                            );
                        }
                        if let Some(content) = estimated {
                            content.paint(&mut list);
                        } else {
                            push_text(
                                &mut list,
                                cell,
                                DisplayRect::new(cell_x, y, merged_width, 20.0),
                                14.0,
                                role,
                                span,
                            );
                        }
                        children.push(AccessibleReadingNode {
                            role: if header {
                                AccessibleReadingRole::TableHeaderCell
                            } else {
                                AccessibleReadingRole::TableCell
                            },
                            text: cell.clone(),
                            source_span: span,
                            bounds: cell_bounds,
                            children: Vec::new(),
                        });
                    }
                    let mut footing_height = 0.0_f32;
                    for (column, rule) in meta.table_footing.iter().enumerate() {
                        let strokes = match rule {
                            crate::table_format::FootingRule::None => 0,
                            crate::table_format::FootingRule::Single => 1,
                            crate::table_format::FootingRule::Double => 2,
                        };
                        if strokes > 0 {
                            footing_height = footing_height.max(1.0 + strokes as f32 * 2.0);
                        }
                        for stroke in 0..strokes {
                            push_vector(
                                &mut list,
                                DisplayRect::new(
                                    x + column as f32 * cell_width + 4.0,
                                    y + row_height + stroke as f32 * 2.0,
                                    (cell_width - 8.0).max(0.0),
                                    0.7,
                                ),
                                VectorShapeType::HorizontalRule,
                                "table-border",
                                span,
                            );
                        }
                    }
                    let reading_height = children
                        .iter()
                        .map(|child| child.bounds.height)
                        .fold(row_height, f32::max);
                    list.push_reading_node(AccessibleReadingNode {
                        role: if header {
                            AccessibleReadingRole::TableHeaderRow
                        } else {
                            AccessibleReadingRole::TableRow
                        },
                        text: meta.table_reading_text(cells),
                        source_span: span,
                        bounds: DisplayRect::new(x, y, width, reading_height),
                        children,
                    });
                    y += row_height
                        + if meta.table_has_row_spans { 0.0 } else { 4.0 }
                        + footing_height;
                    table_row += 1;
                }
                DisplayBlock::UnresolvedAsset(asset) => {
                    let result = resolved.get(&asset.id);
                    let bounds = DisplayRect::new(
                        x,
                        y,
                        result.map_or(asset.estimated_width, |r| r.width) as f32,
                        result.map_or(asset.estimated_height, |r| r.height) as f32,
                    );
                    list.push_item(DisplayItem::Image(DisplayImage {
                        bounds,
                        request_id: asset.id.0,
                        destination: asset.reference.clone(),
                        alt_text: asset.alt_text.clone(),
                        is_resolved: result.is_some(),
                        source_span: span,
                    }));
                    push_reading(
                        &mut list,
                        AccessibleReadingRole::Image,
                        &asset.alt_text,
                        bounds,
                        span,
                    );
                    y += bounds.height + 10.0;
                }
            }
        }
        list
    }
}

fn push_text(
    list: &mut DisplayList,
    text: &str,
    bounds: DisplayRect,
    size: f32,
    role: &str,
    span: SourceSpan,
) {
    list.push_item(DisplayItem::Text(DisplayTextRun {
        fill: None,
        baseline_y: None,
        math_fallback: None,
        bounds,
        text: text.to_owned(),
        font_run: None,
        color_role: role.to_owned(),
        source_span: span,
        font_size: size,
    }));
}

fn push_vector(
    list: &mut DisplayList,
    bounds: DisplayRect,
    shape: VectorShapeType,
    role: &str,
    span: SourceSpan,
) {
    list.push_item(DisplayItem::Vector(DisplayVectorPath {
        bounds,
        shape,
        stroke_width: 2.0,
        color_role: role.to_owned(),
        source_span: span,
    }));
}

fn push_reading(
    list: &mut DisplayList,
    role: AccessibleReadingRole,
    text: &str,
    bounds: DisplayRect,
    span: SourceSpan,
) {
    list.push_reading_node(AccessibleReadingNode {
        role,
        text: text.to_owned(),
        source_span: span,
        bounds,
        children: Vec::new(),
    });
}

// The worklist traverses containers and paragraph inlines iteratively.
// Shared heading/table text helpers are protected by the AST depth audit. All syntax decisions, including reference resolution and table cell
// boundaries, belong to parse_markdown_spanned, not this projection.
enum Work<'a> {
    Block(&'a Block, BlockMeta),
    Item(&'a ListItem, FlowListItem, BlockMeta),
    Note(usize),
    PublicationAssets(&'a [normalize::ImageReference], SourceSpan),
}

fn prepare_document(
    source: &str,
    limits: &FlowDisplayLimits,
    profile: Option<crate::Profile>,
    smart_punctuation: bool,
) -> Result<VecDeque<PreparedBlock>, FlowDisplayError> {
    let document = if smart_punctuation {
        crate::parse::parse_document_spanned_with_smart_punctuation(source, profile)
    } else {
        crate::parse_markdown_spanned_with_profile(source, profile)
    };
    limits::audit_document(&document, source, limits)?;
    let mut normalized = normalize::Normalized::new(&document, limits, profile)?;
    let mut slugs = std::mem::take(&mut normalized.reserved_heading_ids);
    let mut aliases = std::mem::take(&mut normalized.aliases);
    let notes = footnotes::Footnotes::from_blocks(normalized.blocks());
    let mut work = Vec::new();
    // The source frontier still controls admission after reordering: a moved
    // note retains its original definition span, never a synthesized offset.
    for &index in notes.order().iter().rev() {
        work.push(Work::Note(index));
    }
    for group in normalized.groups.iter().rev() {
        for block in group.blocks.iter().rev() {
            work.push(Work::Block(
                block,
                BlockMeta {
                    span: group.span,
                    ..BlockMeta::default()
                },
            ));
        }
        if !group.publication_images.is_empty() {
            work.push(Work::PublicationAssets(
                &group.publication_images,
                group.span,
            ));
        }
    }
    let mut output = Projection::new(limits);
    let mut next_request_id = 1;
    let mut next_list_id = 1_u64;
    let mut next_definition_list = 1_u64;
    let mut list_bytes = 0_usize;
    let mut table_alignment_bytes = 0_usize;
    while let Some(item) = work.pop() {
        match item {
            Work::PublicationAssets(images, span) => {
                let mut meta = BlockMeta {
                    span,
                    publication_only: true,
                    ..BlockMeta::default()
                };
                let mut remaining = output.remaining_bytes();
                for (destination, alt) in images {
                    inline::record_publication_asset(
                        &mut meta,
                        &output,
                        &mut next_request_id,
                        destination,
                        alt,
                        &mut remaining,
                    )?;
                }
                output.push_back(PreparedBlock {
                    block: DisplayBlock::Paragraph {
                        text: String::new(),
                    },
                    meta,
                })?;
            }
            Work::Note(index) => {
                let note = notes.note(index);
                // A compact, navigable note section. Reuse normal heading
                // targets and shaped inline links on native and browser hosts;
                // the original note body remains ordinary rich flow content.
                output.push_back(PreparedBlock {
                    block: DisplayBlock::Heading {
                        level: 6,
                        text: format!("[{}]", notes.number(index)),
                    },
                    meta: BlockMeta {
                        span: note.span,
                        heading_id: Some(notes.anchor(index)),
                        ..BlockMeta::default()
                    },
                })?;
                for block in note.blocks.iter().rev() {
                    work.push(Work::Block(
                        block,
                        BlockMeta {
                            span: note.span,
                            ..BlockMeta::default()
                        },
                    ));
                }
            }
            Work::Item(item, context, mut meta) => {
                // Independently charge retained ancestry before allocating it.
                // Children/image splits share this Arc; transient parent paths
                // are conservatively charged too. Text/output budgets still apply.
                list_bytes = meta
                    .list_path
                    .len()
                    .checked_add(1)
                    .and_then(|n| n.checked_mul(std::mem::size_of::<FlowListItem>()))
                    .and_then(|n| list_bytes.checked_add(n))
                    .filter(|n| *n <= limits.max_output_bytes)
                    .ok_or_else(|| {
                        FlowDisplayError::BudgetExceeded("list ancestry bytes".to_owned())
                    })?;
                let mut path = meta.list_path.to_vec();
                path.push(context);
                meta.list_path = path.into();
                meta.list_depth = meta.list_depth.saturating_add(1);
                meta.ordered = context.ordered;
                let number = context.start.saturating_add(context.item_index as u64);
                meta.marker = Some(if context.ordered {
                    format!("{number}.")
                } else {
                    "•".to_owned()
                });
                meta.task = item.task;
                let first_is_paragraph = matches!(item.blocks.first(), Some(Block::Paragraph(_)));
                if !first_is_paragraph {
                    emit_text(String::new(), &mut meta, &mut output)?;
                }
                for (index, block) in item.blocks.iter().enumerate().rev() {
                    let mut child = meta.clone();
                    if index != 0 {
                        child.marker = None;
                        child.task = None;
                    }
                    work.push(Work::Block(block, child));
                }
            }
            Work::Block(block, mut meta) => match block {
                Block::Heading { level, inlines } => {
                    let native_id = normalized.native_heading_id(block);
                    let id = native_id
                        .map_or_else(|| normalize::heading_id(inlines, &mut slugs), str::to_owned);
                    if native_id.is_none() && !normalized.has_native_heading_ids() {
                        aliases.heading(inlines, &id);
                    }
                    meta.heading_id = Some(id);
                    let (text, runs, images, _) = inline::collect(
                        &notes.inlines(inlines),
                        &mut meta,
                        &output,
                        &mut next_request_id,
                        output.remaining_bytes(),
                    )?;
                    meta.inline_runs = runs;
                    meta.inline_images = images;
                    output.push_back(PreparedBlock {
                        block: DisplayBlock::Heading {
                            level: *level,
                            text,
                        },
                        meta,
                    })?;
                }
                Block::Paragraph(inlines) => {
                    emit_inlines(
                        &notes.inlines(inlines),
                        &mut meta,
                        &mut output,
                        &mut next_request_id,
                    )?;
                }
                Block::CodeBlock { lang, code } => output.push_back(PreparedBlock {
                    block: if lang.as_deref() == Some("math") {
                        DisplayBlock::MathBlock {
                            source: code.clone(),
                        }
                    } else {
                        DisplayBlock::CodeBlock {
                            language: lang.clone(),
                            source: code.clone(),
                        }
                    },
                    meta,
                })?,
                Block::BlockQuote(children) => {
                    meta.quote_depth = meta.quote_depth.saturating_add(1);
                    for child in children.iter().rev() {
                        work.push(Work::Block(child, meta.clone()));
                    }
                }
                Block::List(list) => {
                    let list_id = next_list_id;
                    next_list_id = next_list_id.checked_add(1).ok_or_else(|| {
                        FlowDisplayError::BudgetExceeded("list identities".to_owned())
                    })?;
                    for (index, item) in list.items.iter().enumerate().rev() {
                        work.push(Work::Item(
                            item,
                            FlowListItem {
                                list_id,
                                ordered: list.ordered,
                                start: list.start,
                                item_index: index,
                                task: item.task,
                            },
                            meta.clone(),
                        ));
                    }
                }
                Block::Table(table) => {
                    table_alignment_bytes = table
                        .align
                        .len()
                        .checked_mul(std::mem::size_of::<Align>())
                        .and_then(|bytes| table_alignment_bytes.checked_add(bytes))
                        .filter(|bytes| *bytes <= limits.max_output_bytes)
                        .ok_or_else(|| {
                            FlowDisplayError::BudgetExceeded("table alignment bytes".to_owned())
                        })?;
                    let alignments: std::sync::Arc<[Align]> = table.align.as_slice().into();
                    let geometry = table.spans().unwrap_or_default();
                    let mut span_cursor = geometry.cursor();
                    if table.align.contains(&Align::Decimal) && geometry.is_empty() {
                        let columns = table
                            .rows
                            .iter()
                            .map(Vec::len)
                            .chain([table.align.len(), table.head.len()])
                            .max()
                            .unwrap_or(0);
                        table
                            .rows
                            .len()
                            .checked_mul(columns)
                            .and_then(|cells| {
                                cells.checked_mul(
                                    std::mem::size_of::<crate::table_format::FootingRule>()
                                        + std::mem::size_of::<Option<usize>>(),
                                )
                            })
                            .filter(|bytes| *bytes <= limits.max_output_bytes)
                            .ok_or_else(|| {
                                FlowDisplayError::BudgetExceeded(
                                    "financial table metadata bytes".to_owned(),
                                )
                            })?;
                    }
                    let financial = crate::table_format::financial_rows(table);
                    let rows = financial.as_ref().map_or(table.rows.len(), Vec::len);
                    for index in 0..=rows {
                        let row = if index == 0 {
                            table.head.as_slice()
                        } else if let Some(financial) = &financial {
                            financial[index - 1].cells
                        } else {
                            table.rows[index - 1].as_slice()
                        };
                        let mut cells = Vec::new();
                        let mut row_meta = meta.clone();
                        row_meta.table_alignments = std::sync::Arc::clone(&alignments);
                        let source_row = if index == 0 {
                            0
                        } else {
                            financial
                                .as_ref()
                                .map_or(index, |rows| rows[index - 1].source_index + 1)
                        };
                        row_meta.table_has_row_spans = !geometry.rows.is_empty();
                        if row_meta.table_has_row_spans {
                            (row_meta.table_col_spans, row_meta.table_row_spans) =
                                table_spans::row_maps(
                                    &mut span_cursor,
                                    source_row,
                                    row.len(),
                                    output.remaining_bytes(),
                                )?;
                        } else {
                            row_meta.table_col_spans = table_spans::row_map(
                                geometry.columns,
                                source_row,
                                row.len(),
                                output.remaining_bytes(),
                            )?;
                        }
                        if let Some(financial) = &financial {
                            row_meta.table_source_row = Some(if index == 0 {
                                0
                            } else {
                                financial[index - 1].source_index + 1
                            });
                            if index > 0 {
                                row_meta.table_footing = financial[index - 1].rules.clone();
                                row_meta.table_decimal_anchors = row
                                    .iter()
                                    .enumerate()
                                    .map(|(column, cell)| {
                                        (table.align.get(column) == Some(&Align::Decimal))
                                            .then(|| {
                                                crate::table_format::decimal_cell_text_with_footnotes(
                                                    cell,
                                                    |inline| notes.is_resolved_reference(inline),
                                                )
                                                .and_then(|text| {
                                                    crate::table_format::decimal_anchor(&text)
                                                })
                                            })
                                            .flatten()
                                    })
                                    .collect();
                            }
                        }
                        let mut remaining = output.remaining_bytes()
                            - (row_meta.table_col_spans.len() + row_meta.table_row_spans.len())
                                * std::mem::size_of::<usize>();
                        for cell in row {
                            let (text, runs, images, rest) = inline::collect(
                                &notes.inlines(cell),
                                &mut row_meta,
                                &output,
                                &mut next_request_id,
                                remaining,
                            )?;
                            remaining = rest;
                            cells.push(text);
                            row_meta.cell_runs.push(runs);
                            row_meta.cell_images.push(images);
                        }
                        let block = if index == 0 {
                            DisplayBlock::TableHeader { cells }
                        } else {
                            DisplayBlock::TableRow { cells }
                        };
                        output.push_back(PreparedBlock {
                            block,
                            meta: row_meta,
                        })?;
                    }
                }
                Block::ThematicBreak | Block::PageBreak => output.push_back(PreparedBlock {
                    block: DisplayBlock::Rule,
                    meta,
                })?,
                Block::HtmlBlock(html)
                    if profile != Some(crate::Profile::CommonMarkGfm)
                        && crate::parse::is_page_break_marker(html) =>
                {
                    output.push_back(PreparedBlock {
                        block: DisplayBlock::Rule,
                        meta,
                    })?;
                }
                Block::MathBlock(source) => output.push_back(PreparedBlock {
                    block: DisplayBlock::MathBlock {
                        source: source.clone(),
                    },
                    meta,
                })?,
                Block::HtmlBlock(text) => {
                    let mut remaining = output
                        .remaining_bytes()
                        .checked_sub(text.len())
                        .ok_or_else(|| {
                            FlowDisplayError::BudgetExceeded("HTML output bytes".to_owned())
                        })?;
                    for (destination, alt) in crate::safe_html::image_references(text) {
                        inline::record_publication_asset(
                            &mut meta,
                            &output,
                            &mut next_request_id,
                            &destination,
                            &alt,
                            &mut remaining,
                        )?;
                    }
                    emit_text(text.clone(), &mut meta, &mut output)?;
                }
                // Definitions are rendered once, in numbered note order.
                Block::FootnoteDefinition { .. } => {}
                Block::DefinitionList(items) => {
                    let list_id = next_definition_list;
                    next_definition_list += 1;
                    let depth = meta.list_depth;
                    for (part_index, (is_term, inlines)) in items
                        .iter()
                        .flat_map(|item| {
                            item.terms.iter().map(|term| (true, term)).chain(
                                item.definitions
                                    .iter()
                                    .map(|definition| (false, definition)),
                            )
                        })
                        .enumerate()
                    {
                        meta.definition_part = Some(DefinitionPart {
                            list_id,
                            part_index,
                            is_term,
                        });
                        meta.list_depth = if is_term {
                            depth
                        } else {
                            depth.saturating_add(1)
                        };
                        emit_inlines(
                            &notes.inlines(inlines),
                            &mut meta,
                            &mut output,
                            &mut next_request_id,
                        )?;
                    }
                }
            },
        }
    }
    // A later heading can own the exact spelling of an earlier alias. Resolve
    // only after all headings have been allocated, including moved note bodies.
    let by_heading: HashMap<_, _> = aliases.entries().map(|(alias, id)| (id, alias)).collect();
    // Aliases are optional. Preserve exact navigation if the entire inventory
    // cannot fit the remaining retained-string budget.
    if by_heading.values().map(|alias| alias.len()).sum::<usize>() > output.remaining_bytes() {
        return Ok(output.into_items());
    }
    let mut items = output.into_items();
    if !by_heading.is_empty() {
        for item in &mut items {
            if let Some(alias) = item
                .meta
                .heading_id
                .as_deref()
                .and_then(|id| by_heading.get(id))
            {
                item.meta.heading_alias = Some((*alias).to_owned());
            }
        }
    }
    Ok(items)
}

fn emit_text(
    text: String,
    meta: &mut BlockMeta,
    output: &mut Projection<'_>,
) -> Result<(), FlowDisplayError> {
    if text.trim().is_empty() && meta.marker.is_none() && meta.inline_images.is_empty() {
        meta.inline_runs.clear();
        meta.inline_images.clear();
        return Ok(());
    }
    let block = if meta.marker.is_some() {
        DisplayBlock::ListItem {
            ordered: meta.ordered,
            text,
        }
    } else if meta.quote_depth > 0 {
        DisplayBlock::Quote { text }
    } else {
        DisplayBlock::Paragraph { text }
    };
    output.push_back(PreparedBlock {
        block,
        meta: meta.clone(),
    })?;
    meta.marker = None;
    meta.task = None;
    meta.inline_runs.clear();
    meta.inline_images.clear();
    meta.publication_assets.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn fences_preserve_literal_content_across_every_step_boundary() {
        let cases = [
            ("```rust\nfn main() {}\n```", Some("rust"), "fn main() {}\n"),
            (
                "~~~text\n# literal\n![literal](private.png)\n~~~",
                Some("text"),
                "# literal\n![literal](private.png)\n",
            ),
            ("````text\n```\n~~~\n`````", Some("text"), "```\n~~~\n"),
            (
                "  ```text\n\talpha\n b\n  ```",
                Some("text"),
                "  alpha\nb\n",
            ),
            ("```text\nunterminated", Some("text"), "unterminated\n"),
            ("~~~\n\n\n~~~", None, "\n\n"),
            (
                "```\n  ``` trailing\nend\n```",
                None,
                "  ``` trailing\nend\n",
            ),
            ("```", None, ""),
            ("~~~lang extra words\nbody\n~~~~", Some("lang"), "body\n"),
        ];
        for (source, language, code) in cases {
            for batch in [1, 2, 3, 4, 7, usize::MAX] {
                let mut engine = ResumableFlowDisplay::new(source, batch);
                assert_eq!(
                    engine.process_all().unwrap(),
                    vec![DisplayBlock::CodeBlock {
                        language: language.map(str::to_owned),
                        source: code.to_owned(),
                    }],
                    "source={source:?}, batch={batch}"
                );
                assert!(engine.unresolved_assets().is_empty());
                assert!(engine.is_finished());
                assert!(engine.step().unwrap().is_none());
            }
        }
    }

    #[test]
    fn fence_buffering_yields_without_exceeding_line_budget() {
        let mut engine = ResumableFlowDisplay::new("```text\nfirst\nsecond\n```", 1);
        for expected_line in 1..=3 {
            let step = engine.step().unwrap().unwrap();
            assert!(step.blocks.is_empty());
            assert!(step.has_more);
            assert_eq!(engine.current_line, expected_line);
        }
        let last = engine.step().unwrap().unwrap();
        assert_eq!(last.blocks.len(), 1);
        assert!(!last.has_more);
        assert!(engine.is_finished());
    }

    #[test]
    fn invalid_fences_and_single_pipe_follow_shared_parser_semantics() {
        for source in ["|", "```info`", "~~"] {
            let mut engine = ResumableFlowDisplay::new(source, 1);
            assert_eq!(
                engine.process_all().unwrap(),
                vec![DisplayBlock::Paragraph {
                    text: source.to_owned(),
                }]
            );
        }
        // Four columns of indentation are CODE, not ordinary prose. The old
        // secondary parser's Paragraph expectation was contrary to the core.
        for source in ["    ```rust", "\t~~~"] {
            let mut engine = ResumableFlowDisplay::new(source, 1);
            assert!(matches!(
                &engine.process_all().unwrap()[0],
                DisplayBlock::CodeBlock { language: None, .. }
            ));
        }
    }

    #[test]
    fn source_line_offsets_count_empty_lines_unicode_and_crlf() {
        // A blank line keeps the image a figure of its own; next to text it
        // is laid out inline since b30c4c00.
        let source = "é\r\n\r\né\r\n\r\n![image](x.png)\r\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        let starts: Vec<_> = engine.lines.iter().map(|line| line.start_offset).collect();
        assert_eq!(starts, vec![0, 4, 6, 10, 12]);
        engine.process_all().unwrap();
        let index = engine
            .blocks()
            .iter()
            .position(|block| matches!(block, DisplayBlock::UnresolvedAsset(_)))
            .unwrap();
        let span = engine.source_span_for_block(index).unwrap();
        assert!(span.contains(12));
        assert_eq!(engine.unresolved_assets()[0].source_offset, span.start);
        assert!(span.slice(source).unwrap().contains("![image](x.png)"));
    }

    #[test]
    fn resolved_image_dimensions_reflow_following_content() {
        // A blank line keeps the image a figure of its own; next to text it
        // is laid out inline since b30c4c00.
        let mut engine = ResumableFlowDisplay::new("![image](x.png)\n\nafter", 8);
        engine.process_all().unwrap();
        let id = engine.unresolved_assets()[0].id;
        let before = engine.to_display_list();
        assert_eq!(before.reading_order()[1].bounds.y, 250.0);
        engine
            .provide_asset(AssetResult {
                request_id: id,
                generation: 1,
                width: 640,
                height: 480,
                bytes: Some(vec![1]),
            })
            .unwrap();
        let after = engine.to_display_list();
        let DisplayItem::Image(image) = &after.items()[0] else {
            panic!("expected image");
        };
        assert!(image.is_resolved);
        assert_eq!(image.bounds, DisplayRect::new(0.0, 0.0, 640.0, 480.0));
        assert_eq!(after.reading_order()[1].bounds.y, 490.0);
        assert_eq!(before.reading_order()[1].bounds.y, 250.0);
    }

    #[test]
    fn generation_change_invalidates_and_reissues_resolved_assets() {
        let mut engine = ResumableFlowDisplay::new("![one](a.png)\n![two](b.png)", 8);
        engine.process_all().unwrap();
        let id = engine.unresolved_assets()[0].id;
        let result = AssetResult {
            request_id: id,
            generation: 1,
            width: 640,
            height: 480,
            bytes: Some(vec![1]),
        };
        engine.provide_asset(result.clone()).unwrap();
        engine.set_generation(1);
        assert!(engine.is_asset_resolved(id));
        assert_eq!(engine.unresolved_assets().len(), 1);
        engine.set_generation(2);
        assert!(!engine.is_asset_resolved(id));
        assert!(engine.resolved_assets().is_empty());
        assert_eq!(engine.unresolved_assets().len(), 2);
        assert!(
            engine
                .unresolved_assets()
                .iter()
                .all(|req| req.generation == 2)
        );
        assert_eq!(
            engine.provide_asset(result.clone()),
            Err(FlowDisplayError::StaleAssetGeneration {
                expected: 2,
                actual: 1,
            })
        );
        assert_eq!(engine.unresolved_assets().len(), 2);
        engine
            .provide_asset(AssetResult {
                generation: 2,
                ..result
            })
            .unwrap();
        assert!(engine.is_asset_resolved(id));
        assert_eq!(engine.unresolved_assets().len(), 1);
    }

    #[test]
    fn paragraphs_setext_and_forward_references_use_the_shared_ast() {
        let source =
            "Title\n=====\n\nA **bold** [reference][r]\ncontinues.\n\n[r]: https://example.com\n";
        for batch in [1, 2, 8, usize::MAX] {
            let mut engine = ResumableFlowDisplay::new(source, batch);
            assert_eq!(
                engine.process_all().unwrap(),
                vec![
                    DisplayBlock::Heading {
                        level: 1,
                        text: "Title".to_owned()
                    },
                    DisplayBlock::Paragraph {
                        text: "A bold reference continues.".to_owned()
                    },
                ]
            );
        }
    }

    #[test]
    fn tables_have_real_headers_and_are_not_inferred_from_lone_pipe_lines() {
        let source = "| Name | Value |\n| --- | --- |\n| **row** | `code` |\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        assert_eq!(
            engine.process_all().unwrap(),
            vec![
                DisplayBlock::TableHeader {
                    cells: vec!["Name".to_owned(), "Value".to_owned()]
                },
                DisplayBlock::TableRow {
                    cells: vec!["row".to_owned(), "code".to_owned()]
                },
            ]
        );
        let list = engine.to_display_list();
        assert_eq!(
            list.reading_order()[0].role,
            AccessibleReadingRole::TableHeaderRow
        );
        assert_eq!(
            list.reading_order()[0].children[0].role,
            AccessibleReadingRole::TableHeaderCell
        );
        assert_eq!(list.reading_order()[1].children[1].text, "code");
        let mut prose = ResumableFlowDisplay::new("| not | a table |", 1);
        assert!(matches!(
            &prose.process_all().unwrap()[0],
            DisplayBlock::Paragraph { .. }
        ));
    }

    #[test]
    fn nested_lists_keep_start_numbers_tasks_and_code_semantics() {
        let source = "3. first\n   - [x] child\n\n   ```text\n   # literal\n   ```\n4. last\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        engine.process_all().unwrap();
        let list = engine.to_display_list();
        assert!(
            list.items()
                .iter()
                .any(|item| matches!(item, DisplayItem::Text(run) if run.text == "3."))
        );
        assert!(
            list.items()
                .iter()
                .any(|item| matches!(item, DisplayItem::Text(run) if run.text == "4."))
        );
        assert!(list.items().iter().any(|item| matches!(item, DisplayItem::Vector(path) if path.shape == VectorShapeType::CheckboxCheck)));
        assert!(engine.blocks().iter().any(|block| matches!(block, DisplayBlock::CodeBlock { source, .. } if source == "# literal\n")));
        assert!(
            list.reading_order()
                .iter()
                .any(|node| node.text.contains("child") && node.bounds.x >= 40.0)
        );
    }

    #[test]
    fn inline_and_reference_images_are_requests_but_code_is_not() {
        let source = "before ![caption][picture] after\n\n`![literal](never.png)`\n\n[picture]: actual.png\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        engine.process_all().unwrap();
        assert_eq!(engine.unresolved_assets().len(), 1);
        assert_eq!(engine.unresolved_assets()[0].url, "actual.png");
        assert_eq!(engine.unresolved_assets()[0].alt_text, "caption");
        assert!(engine.blocks().iter().any(|block| matches!(block, DisplayBlock::Paragraph { text } if text.contains("![literal](never.png)"))));
    }

    #[test]
    fn complete_container_emission_is_bounded_independently_of_source_lines() {
        let source = (0..100)
            .map(|n| format!("- item {n}\n"))
            .collect::<String>();
        let mut engine = ResumableFlowDisplay::new(&source, 1);
        let mut count = 0;
        while let Some(step) = engine.step().unwrap() {
            assert!(step.blocks.len() <= 1);
            count += 1;
            assert!(
                count <= 200,
                "source plus output work bounds the number of steps"
            );
        }
        assert_eq!(engine.blocks().len(), 100);
        assert!(engine.is_finished());
    }

    #[test]
    fn heading_collisions_and_all_display_spans_are_deterministic() {
        let source = "## Repeat\n\n## Repeat-2\n\n## Repeat\n\n> quote\n\n![pic](x.png)\n";
        let mut whole = ResumableFlowDisplay::new(source, usize::MAX);
        whole.process_all().unwrap();
        let expected = whole.to_display_list();
        let ids: Vec<_> = expected
            .anchors()
            .map(|anchor| anchor.anchor_id.as_str())
            .collect();
        assert_eq!(ids, vec!["repeat", "repeat-2", "repeat-3"]);
        for item in expected.items() {
            assert!(!item.source_span().is_empty());
            assert!(item.source_span().slice(source).is_some());
        }
        for batch in [1, 2, 3, 5] {
            let mut stepped = ResumableFlowDisplay::new(source, batch);
            stepped.process_all().unwrap();
            assert_eq!(stepped.to_display_list(), expected);
            assert_eq!(stepped.blocks(), whole.blocks());
        }
    }

    #[test]
    fn table_alignment_metadata_survives_steps_without_leaking_between_tables() {
        let source = "| L | C | R | N |\n| :--- | :---: | ---: | --- |\n| a | b | c | d |\n\nafter\n\n> | R | L |\n> | ---: | :--- |\n> | x | y |\n";
        for batch in [1, 2, usize::MAX] {
            let mut engine = ResumableFlowDisplay::new(source, batch);
            engine.process_all().unwrap();
            let expected = [Align::Left, Align::Center, Align::Right, Align::None];
            assert_eq!(
                engine.table_alignments_for_block(0),
                Some(expected.as_slice())
            );
            assert_eq!(
                engine.table_alignments_for_block(1),
                Some(expected.as_slice())
            );
            assert!(std::sync::Arc::ptr_eq(
                &engine.metadata[0].table_alignments,
                &engine.metadata[1].table_alignments
            ));
            assert!(engine.table_alignments_for_block(2).is_none());
            assert_eq!(
                engine.table_alignments_for_block(3),
                Some([Align::Right, Align::Left].as_slice())
            );
            assert_eq!(
                engine.table_alignments_for_block(4),
                Some([Align::Right, Align::Left].as_slice())
            );
            assert!(engine.table_alignments_for_block(5).is_none());
            engine.set_generation(2);
            assert_eq!(
                engine.table_alignments_for_block(0),
                Some(expected.as_slice())
            );
        }
    }
}
