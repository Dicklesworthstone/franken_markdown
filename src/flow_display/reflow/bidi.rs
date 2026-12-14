//! Paragraph-aware directional reflow over an explicitly directed host shaper.
//! The existing four-argument shaper remains the default provider.

use super::styled::{measurement_window_end, validate_ranges};
use super::{FlowInlineStyle, FlowLayoutError, FlowTextRole, Reflow, validate_run};
use crate::display::{DisplayItem, DisplayRect, DisplayTextRun, VectorShapeType};
use crate::flow_display::FlowInlineRun;
use crate::span::SourceSpan;
use crate::text::text_run::bidi::{BidiParagraph, LineError, MAX_LINE_SCALARS};
use crate::text::{Direction, OwnedTextRun, TextRunMetrics};
use std::ops::Range;

/// Resolved shaping context for one contiguous fragment of original text.
/// The callback must keep that text in logical order and apply glyph mirroring
/// for RTL punctuation without changing its source spelling or cluster ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowShapingContext {
    pub direction: Direction,
    pub script: [u8; 4],
}

pub(super) trait ShapeProvider {
    fn shape_run(
        &mut self,
        text: &str,
        size: f32,
        role: FlowTextRole,
        style: FlowInlineStyle,
        context: Option<FlowShapingContext>,
    ) -> Result<OwnedTextRun, String>;

    fn bidi_direction(&self) -> Option<Direction> {
        None
    }
}

impl<F: ?Sized> ShapeProvider for F
where
    F: FnMut(&str, f32, FlowTextRole, FlowInlineStyle) -> Result<OwnedTextRun, String>,
{
    fn shape_run(
        &mut self,
        text: &str,
        size: f32,
        role: FlowTextRole,
        style: FlowInlineStyle,
        _context: Option<FlowShapingContext>,
    ) -> Result<OwnedTextRun, String> {
        self(text, size, role, style)
    }
}

pub(super) struct BidiShaper<'a, F> {
    direction: Direction,
    shape: &'a mut F,
}

impl<'a, F> BidiShaper<'a, F> {
    pub(super) fn new(direction: Direction, shape: &'a mut F) -> Self {
        Self { direction, shape }
    }
}

impl<F> ShapeProvider for BidiShaper<'_, F>
where
    F: FnMut(
        &str,
        f32,
        FlowTextRole,
        FlowInlineStyle,
        FlowShapingContext,
    ) -> Result<OwnedTextRun, String>,
{
    fn shape_run(
        &mut self,
        text: &str,
        size: f32,
        role: FlowTextRole,
        style: FlowInlineStyle,
        context: Option<FlowShapingContext>,
    ) -> Result<OwnedTextRun, String> {
        let context = match context {
            Some(context) => context,
            // List markers are generated decorations, not source paragraphs.
            // They include a bullet outside the admitted paragraph repertoire.
            None if role == FlowTextRole::Marker => FlowShapingContext {
                direction: Direction::LeftToRight,
                script: *b"latn",
            },
            None => {
                // A diagram label or formula fallback can reach the low-level
                // shaping method directly. Never assign a mixed run one false
                // direction merely because it bypassed ordinary prose layout.
                let paragraph =
                    BidiParagraph::new(text, self.direction).map_err(|error| error.to_string())?;
                let spans = paragraph
                    .shaping_spans(0..text.len())
                    .map_err(|error| error.to_string())?;
                if spans.len() > 1 {
                    return Err(
                        "mixed-direction text requires the paragraph reflow path".to_owned()
                    );
                }
                spans.first().map_or(
                    FlowShapingContext {
                        // Empty generated labels have no resolved direction.
                        // The strict Latin shaper admits the LTR empty run.
                        direction: Direction::LeftToRight,
                        script: *b"latn",
                    },
                    |(span, script)| FlowShapingContext {
                        direction: span.direction(),
                        script: *script,
                    },
                )
            }
        };
        let run = (self.shape)(text, size, role, style, context)?;
        if run.context.direction != context.direction || run.context.script != context.script {
            return Err("host shaper did not honor the resolved direction and script".to_owned());
        }
        Ok(run)
    }

    fn bidi_direction(&self) -> Option<Direction> {
        Some(self.direction)
    }
}

struct Fragment {
    bytes: Range<usize>,
    run_index: usize,
    run: OwnedTextRun,
    size: f32,
    x: f32,
}

struct Cluster {
    bytes: Range<usize>,
    advance: f32,
    word_break: bool,
}

fn original_runs<'a>(
    text: &str,
    runs: &'a [FlowInlineRun],
) -> std::borrow::Cow<'a, [FlowInlineRun]> {
    if runs.is_empty() && !text.is_empty() {
        std::borrow::Cow::Owned(vec![FlowInlineRun {
            range: 0..text.len(),
            style: FlowInlineStyle::default(),
            link: None,
            math: None,
        }])
    } else {
        std::borrow::Cow::Borrowed(runs)
    }
}

fn arabic_joining_scalar(scalar: char) -> bool {
    matches!(scalar, '\u{620}'..='\u{65f}' | '\u{670}')
}

fn validate_style_boundaries(text: &str, runs: &[FlowInlineRun]) -> Result<(), FlowLayoutError> {
    validate_ranges(text, runs)?;
    for pair in runs.windows(2) {
        let at = pair[0].range.end;
        let left = text[..at].chars().next_back();
        let right = text[at..].chars().next();
        if (pair[0].style != pair[1].style || pair[0].link != pair[1].link)
            && left.is_some_and(arabic_joining_scalar)
            && right.is_some_and(arabic_joining_scalar)
        {
            return Err(FlowLayoutError::UnsupportedBidirectional(
                "Arabic joining across an intra-word inline boundary",
            ));
        }
    }
    Ok(())
}

impl<F: ?Sized + ShapeProvider> Reflow<'_, F> {
    fn bidi_charge(&mut self, bytes: usize) -> Result<(), FlowLayoutError> {
        self.shape_bytes = self
            .shape_bytes
            .checked_add(bytes)
            .filter(|total| *total <= self.options.max_total_shape_bytes)
            .ok_or(FlowLayoutError::BudgetExceeded("total shaping bytes"))?;
        Ok(())
    }

    fn directed_shape(
        &mut self,
        text: &str,
        size: f32,
        role: FlowTextRole,
        style: FlowInlineStyle,
        context: FlowShapingContext,
    ) -> Result<OwnedTextRun, FlowLayoutError> {
        if !size.is_finite() || size <= 0.0 {
            return Err(FlowLayoutError::InvalidOptions);
        }
        if text.len() > self.options.max_shape_bytes {
            return Err(FlowLayoutError::BudgetExceeded("bytes per shaping call"));
        }
        self.bidi_charge(text.len())?;
        let run = self
            .shape
            .shape_run(text, size, role, style, Some(context))
            .map_err(FlowLayoutError::Shaping)?;
        validate_run(&run, text, size)?;
        Ok(run)
    }

    /// Original paragraph-relative range in, visual fragments out. Style
    /// boundaries split a directional span without changing its resolved level.
    /// Source ranges include the enclosing physical paragraph's byte origin.
    #[allow(clippy::too_many_arguments)]
    fn bidi_fragments(
        &mut self,
        paragraph: &BidiParagraph<'_>,
        offset: usize,
        runs: &[FlowInlineRun],
        range: Range<usize>,
        size: f32,
        role: FlowTextRole,
    ) -> Result<Vec<Fragment>, FlowLayoutError> {
        self.bidi_charge(range.len())?;
        let spans = paragraph
            .shaping_spans(range)
            .map_err(FlowLayoutError::Bidirectional)?;
        let mut fragments = Vec::new();
        for (span, script) in spans {
            let context = FlowShapingContext {
                direction: span.direction(),
                script,
            };
            let start = offset + span.byte_range.start;
            let end = offset + span.byte_range.end;
            let first = runs.partition_point(|run| run.range.end <= start);
            let last = runs.partition_point(|run| run.range.start < end);
            let before = fragments.len();
            for (index, spec) in runs.iter().enumerate().take(last).skip(first) {
                let bytes = start.max(spec.range.start)..end.min(spec.range.end);
                let fragment_size = self.inline_size(size, spec.style);
                let run = self.directed_shape(
                    &paragraph.text()[bytes.start - offset..bytes.end - offset],
                    fragment_size,
                    role,
                    spec.style,
                    context,
                )?;
                fragments.push(Fragment {
                    bytes,
                    run_index: index,
                    run,
                    size: fragment_size,
                    x: 0.0,
                });
            }
            if context.direction == Direction::RightToLeft {
                fragments[before..].reverse();
            }
        }
        Ok(fragments)
    }

    #[allow(clippy::too_many_arguments)]
    fn bidi_window_end(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        role: FlowTextRole,
        paragraph: &BidiParagraph<'_>,
        offset: usize,
        start: usize,
        physical_end: usize,
    ) -> Result<usize, FlowLayoutError> {
        let mut limit = self.options.max_shape_bytes.min(MAX_LINE_SCALARS);
        loop {
            let end = measurement_window_end(text, runs, role, start, physical_end, limit)?;
            self.bidi_charge(end - start)?;
            match paragraph.shaping_spans(start - offset..end - offset) {
                Ok(_) => return Ok(end),
                // A large measurement window can contain more directional
                // runs than any eventual output line. Reduce only this scratch
                // window, preserving the resolved full paragraph and all final
                // line limits. Every speculative scan shares the byte budget.
                Err(LineError::BudgetExceeded) if end - start > 1 => {
                    limit = (end - start) / 2;
                }
                Err(error) => return Err(FlowLayoutError::Bidirectional(error)),
            }
        }
    }

    fn bidi_clusters(
        &mut self,
        paragraph: &BidiParagraph<'_>,
        offset: usize,
        runs: &[FlowInlineRun],
        range: Range<usize>,
        size: f32,
        role: FlowTextRole,
    ) -> Result<Vec<Cluster>, FlowLayoutError> {
        let fragments = self.bidi_fragments(paragraph, offset, runs, range, size, role)?;
        let mut clusters = Vec::new();
        for fragment in fragments {
            for cluster in &fragment.run.clusters {
                let bytes = fragment.bytes.start + cluster.byte_range.start
                    ..fragment.bytes.start + cluster.byte_range.end;
                clusters.push(Cluster {
                    word_break: paragraph.text()[bytes.start - offset..bytes.end - offset]
                        .chars()
                        .all(|scalar| scalar == ' '),
                    bytes,
                    advance: cluster.advance(),
                });
            }
        }
        clusters.sort_unstable_by_key(|cluster| cluster.bytes.start);
        Ok(clusters)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bidirectional_text(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        x: f32,
        y: f32,
        width: f32,
        size: f32,
        leading: f32,
        role: FlowTextRole,
        color: &str,
        span: SourceSpan,
    ) -> Result<f32, FlowLayoutError> {
        let direction = self
            .shape
            .bidi_direction()
            .ok_or(FlowLayoutError::InvalidShapedRun)?;
        let runs = original_runs(text, runs);
        validate_style_boundaries(text, &runs)?;
        let leading = if runs.iter().any(|run| run.style.code) {
            leading.max(self.inline_size(
                size,
                FlowInlineStyle {
                    code: true,
                    ..FlowInlineStyle::default()
                },
            ))
        } else {
            leading
        };
        let mut height = 0.0;
        let mut offset = 0;
        for physical in text.split_terminator('\n') {
            self.bidi_charge(physical.len())?;
            let paragraph =
                BidiParagraph::new(physical, direction).map_err(FlowLayoutError::Bidirectional)?;
            if physical.is_empty() {
                height += self.begin_line(y + height, leading, None)?.height;
                offset += 1;
                continue;
            }
            let physical_end = offset + physical.len();
            let mut start = offset;
            while start < physical_end {
                // Byte capping also bounds scalar count, including pure ASCII.
                // A work window must end at a safe contextual boundary; its
                // unfinished last line is carried forward, never published.
                let window_end = self.bidi_window_end(
                    text,
                    &runs,
                    role,
                    &paragraph,
                    offset,
                    start,
                    physical_end,
                )?;
                let clusters = self.bidi_clusters(
                    &paragraph,
                    offset,
                    &runs,
                    start - offset..window_end - offset,
                    size,
                    role,
                )?;
                let mut first = 0;
                while first < clusters.len() {
                    let mut end = first;
                    let mut advance = 0.0;
                    let mut word_break = None;
                    while end < clusters.len() {
                        let next = advance + clusters[end].advance;
                        if next > width && end > first {
                            break;
                        }
                        advance = next;
                        if clusters[end].word_break {
                            word_break = Some(end + 1);
                        }
                        end += 1;
                        if next > width {
                            break;
                        }
                    }
                    if end == clusters.len() && window_end < physical_end {
                        if first == 0 {
                            return Err(FlowLayoutError::BudgetExceeded(
                                "shaping window cannot settle a line",
                            ));
                        }
                        break;
                    }
                    if end < clusters.len() && role != FlowTextRole::Code {
                        end = word_break.unwrap_or(end);
                    }
                    let start_byte = clusters[first].bytes.start;
                    let (mut fragments, final_width) = loop {
                        let end_byte = clusters[end - 1].bytes.end;
                        let fragments = self.bidi_fragments(
                            &paragraph,
                            offset,
                            &runs,
                            start_byte - offset..end_byte - offset,
                            size,
                            role,
                        )?;
                        let final_width: f32 = fragments
                            .iter()
                            .map(|fragment| fragment.run.total_advance)
                            .sum();
                        if !final_width.is_finite() {
                            return Err(FlowLayoutError::InvalidShapedRun);
                        }
                        if final_width <= width {
                            break (fragments, final_width);
                        }
                        if end == first + 1 {
                            return Err(FlowLayoutError::ClusterTooWide {
                                advance: final_width,
                                available: width,
                            });
                        }
                        end -= 1;
                    };
                    let mut metrics = Some(TextRunMetrics {
                        ascent: 0.0,
                        descent: 0.0,
                    });
                    for fragment in &fragments {
                        if let Some(current) = &mut metrics {
                            if let Some(other) = fragment.run.vertical_metrics {
                                current.ascent = current.ascent.max(other.ascent);
                                current.descent = current.descent.max(other.descent);
                            } else {
                                metrics = None;
                            }
                        }
                    }
                    let line = self.begin_line(y + height, leading, metrics)?;
                    let mut pen = self.line_start(x, width, final_width, direction);
                    for fragment in &mut fragments {
                        fragment.x = pen;
                        pen += fragment.run.total_advance;
                    }
                    // Keep selection/copy traversal in source order. Spatial
                    // positions already carry the independent visual order.
                    fragments.sort_unstable_by_key(|fragment| fragment.bytes.start);
                    for fragment in fragments {
                        let spec = &runs[fragment.run_index];
                        let bounds = DisplayRect::new(
                            fragment.x,
                            y + height,
                            fragment.run.total_advance,
                            line.height,
                        );
                        let ink = if spec.active_link_target().is_some() {
                            "link"
                        } else if spec.style.code {
                            "code"
                        } else {
                            color
                        };
                        self.item(DisplayItem::Text(DisplayTextRun {
                            bounds,
                            text: fragment.run.logical_text.clone(),
                            font_run: Some(fragment.run),
                            color_role: ink.to_owned(),
                            fill: None,
                            source_span: span,
                            font_size: fragment.size,
                            baseline_y: line.baseline_y,
                            math_fallback: None,
                        }))?;
                        if spec.style.strikethrough && bounds.width > 0.0 {
                            self.vector(
                                DisplayRect::new(
                                    bounds.x,
                                    bounds.y + bounds.height * 0.5,
                                    bounds.width,
                                    1.0,
                                ),
                                VectorShapeType::HorizontalRule,
                                "strikethrough",
                                span,
                            )?;
                        }
                        if let Some(target) = spec.active_link_target() {
                            self.link_anchor(target, bounds, span)?;
                        }
                    }
                    height += line.height;
                    first = end;
                }
                start = clusters
                    .get(first)
                    .map_or(window_end, |cluster| cluster.bytes.start);
            }
            offset = physical_end + 1;
        }
        if height == 0.0 {
            height = self.begin_line(y, leading, None)?.height;
        }
        Ok(height)
    }

    pub(super) fn bidirectional_measures(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        role: FlowTextRole,
    ) -> Result<(f64, f64), FlowLayoutError> {
        let direction = self
            .shape
            .bidi_direction()
            .ok_or(FlowLayoutError::InvalidShapedRun)?;
        let runs = original_runs(text, runs);
        validate_style_boundaries(text, &runs)?;
        let mut minimum = 1.0_f64;
        let mut preferred = 1.0_f64;
        let mut offset = 0;
        for physical in text.split_terminator('\n') {
            self.bidi_charge(physical.len())?;
            let paragraph =
                BidiParagraph::new(physical, direction).map_err(FlowLayoutError::Bidirectional)?;
            let physical_end = offset + physical.len();
            let mut start = offset;
            let mut advance = 0.0_f64;
            while start < physical_end {
                let window_end = self.bidi_window_end(
                    text,
                    &runs,
                    role,
                    &paragraph,
                    offset,
                    start,
                    physical_end,
                )?;
                let clusters = self.bidi_clusters(
                    &paragraph,
                    offset,
                    &runs,
                    start - offset..window_end - offset,
                    self.options.body_size,
                    role,
                )?;
                // The safe window ends before a space or at paragraph end.
                // Whole words and their contextual shaped clusters are present.
                for cluster in clusters {
                    minimum = minimum.max(f64::from(cluster.advance));
                    advance += f64::from(cluster.advance);
                }
                start = window_end;
            }
            if !advance.is_finite() {
                return Err(FlowLayoutError::InvalidShapedRun);
            }
            preferred = preferred.max(advance);
            offset = physical_end + 1;
        }
        Ok((minimum, preferred.max(minimum)))
    }

    pub(super) fn bidirectional_decimal_measure(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        role: FlowTextRole,
        anchor: usize,
    ) -> Result<Option<super::financial::DecimalMeasure>, FlowLayoutError> {
        let direction = self
            .shape
            .bidi_direction()
            .ok_or(FlowLayoutError::InvalidShapedRun)?;
        let runs = original_runs(text, runs);
        validate_style_boundaries(text, &runs)?;
        self.bidi_charge(text.len())?;
        let paragraph =
            BidiParagraph::new(text, direction).map_err(FlowLayoutError::Bidirectional)?;
        let fragments = self.bidi_fragments(
            &paragraph,
            0,
            &runs,
            0..text.len(),
            self.options.body_size,
            role,
        )?;
        let before_dot = text.as_bytes().get(anchor) == Some(&b'.');
        let mut advance = 0.0_f32;
        let mut before = None;
        for fragment in fragments {
            for cluster in &fragment.run.clusters {
                let boundary = fragment.bytes.start
                    + if before_dot {
                        cluster.byte_range.start
                    } else {
                        cluster.byte_range.end
                    };
                if boundary == anchor {
                    // A numeric suffix can resolve RTL while the digits are
                    // LTR. An integer's decimal anchor belongs to its final
                    // digit, not the visually distant following parenthesis.
                    let leading_left = fragment.run.context.direction == Direction::LeftToRight;
                    before = Some(
                        advance
                            + if before_dot == leading_left {
                                cluster.x_start
                            } else {
                                cluster.x_end
                            },
                    );
                }
            }
            advance += fragment.run.total_advance;
        }
        if !advance.is_finite() {
            return Err(FlowLayoutError::InvalidShapedRun);
        }
        // A host cluster crossing the original numeric anchor stays whole;
        // preserve the existing physical-right-alignment policy in that case.
        Ok(before.map(|before| super::financial::DecimalMeasure {
            before,
            after: (advance - before).max(0.0),
        }))
    }

    pub(super) fn admit_bidi_objects(&self, text: &str) -> Result<(), FlowLayoutError> {
        if self.shape.bidi_direction().is_some_and(|direction| {
            direction == Direction::RightToLeft
                || text
                    .chars()
                    .any(|scalar| matches!(scalar, '\u{600}'..='\u{6ff}'))
        }) {
            return Err(FlowLayoutError::UnsupportedBidirectional(
                "bidirectional inline images and mathematics",
            ));
        }
        Ok(())
    }
}
