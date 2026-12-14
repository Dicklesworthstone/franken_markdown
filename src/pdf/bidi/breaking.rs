//! Cluster-owned Knuth–Plass items and bounded final-line fitting.
//!
//! The legacy paragraph builder's scalar-count emergency points cannot be
//! used for Arabic: they can orphan a mark or divide a required lam–alef
//! ligature. Measure whole words in their original paragraph context and
//! admit intra-word breaks only at the retained shaper's source boundaries.

use super::*;
use std::collections::BTreeSet;

struct Items {
    values: Vec<ParagraphItem>,
    sources: Vec<Option<Range<usize>>>,
    boundaries: BTreeSet<usize>,
}

impl Items {
    fn push(&mut self, item: ParagraphItem, source: Option<Range<usize>>) {
        self.values.push(item);
        self.sources.push(source);
    }

    fn text_box(&mut self, source: Range<usize>, width: f32) {
        self.push(
            ParagraphItem::Box(TextBox {
                text: String::new(),
                runs: Default::default(),
                width: lu_from_points_f32(width),
                protrusion: Default::default(),
            }),
            Some(source),
        );
    }

    fn penalty(&mut self, penalty: i32) {
        self.push(
            ParagraphItem::Penalty(Penalty {
                width: LayoutUnit::ZERO,
                penalty,
                flagged: false,
            }),
            None,
        );
    }
}

fn build(
    source: &Source,
    paragraph: &BidiParagraph<'_>,
    width: f32,
    size: f32,
    cx: ShapingCx<'_>,
    budget: &mut ShapeBudget,
) -> std::result::Result<Items, String> {
    let mut items = Items {
        values: Vec::new(),
        sources: Vec::new(),
        boundaries: BTreeSet::from([0]),
    };
    let mut start = 0;
    while start < source.text.len() {
        let end = source.text[start..]
            .find(' ')
            .map_or(source.text.len(), |at| start + at);
        if start < end {
            let mut clusters = shape_line(source, paragraph, start..end, size, cx, budget)?;
            clusters.sort_by_key(|(at, _)| *at);
            for (at, segment) in &clusters {
                items.boundaries.insert(*at + segment.text.len());
            }
            let natural = clusters
                .iter()
                .map(|(_, segment)| segment.width)
                .sum::<f32>();
            if natural <= width + VERIFY_OVERSHOOT_TOLERANCE_PT {
                items.text_box(start..end, natural);
            } else {
                let last = clusters.len().saturating_sub(1);
                for (index, (at, segment)) in clusters.into_iter().enumerate() {
                    items.text_box(at..at + segment.text.len(), segment.width);
                    if index != last {
                        items.penalty(EMERGENCY_BREAK_PENALTY);
                    }
                }
            }
        }
        if end < source.text.len() {
            if source.hard_breaks.contains(&end) {
                items.penalty(FORCED_BREAK_PENALTY);
            } else {
                let space = shape_line(source, paragraph, end..end + 1, size, cx, budget)?;
                let advance = space.iter().map(|(_, segment)| segment.width).sum::<f32>();
                items.push(
                    ParagraphItem::Glue(default_interword_glue(lu_from_points_f32(advance))),
                    None,
                );
            }
            items.boundaries.insert(end + 1);
        }
        start = end.saturating_add(1);
    }
    if !matches!(
        items.values.last(),
        Some(ParagraphItem::Penalty(Penalty {
            penalty: FORCED_BREAK_PENALTY,
            ..
        }))
    ) {
        items.penalty(FORCED_BREAK_PENALTY);
    }
    Ok(items)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn layout(
    source: &Source,
    paragraph: &BidiParagraph<'_>,
    left: f32,
    width: LayoutUnit,
    size: f32,
    gap_after: f32,
    policy: ParagraphPolicy,
    cx: &mut LayoutCx<'_>,
) -> std::result::Result<Vec<Line>, String> {
    // Measurement and every final-line retry share one paragraph budget.
    let mut budget = ShapeBudget::new();
    let items = build(
        source,
        paragraph,
        width.to_points_f32(),
        size,
        ShapingCx {
            faces: cx.faces,
            link_targets: &cx.links.targets,
        },
        &mut budget,
    )?;
    cx.break_paragraph(&items.values, width, policy, size);
    if cx.line_breaks.is_empty() {
        return Err(failure("no bounded paragraph line layout is available"));
    }
    let ranges: Vec<_> = cx
        .line_breaks
        .iter()
        .filter_map(|line| {
            let mut parts = items.sources[line.start..line.end].iter().flatten();
            let first = parts.next()?;
            let last = parts.next_back().unwrap_or(first);
            Some(first.start..last.end)
        })
        .collect();
    let fitted = fit_ranges(
        source,
        paragraph,
        ranges,
        &items.boundaries,
        left,
        width.to_points_f32(),
        size,
        policy.justify,
        paragraph.base_direction() == Direction::RightToLeft,
        ShapingCx {
            faces: cx.faces,
            link_targets: &cx.links.targets,
        },
        &mut budget,
    )
    .map_err(FitError::message)?;
    let mut lines: Vec<_> = fitted
        .into_iter()
        .map(|fitted| Line {
            size,
            gap_after: 0.0,
            rule: false,
            rule_x: 0.0,
            quote_bars: Vec::new(),
            bg: 0,
            shade: false,
            flow: FlowMark::default(),
            list_path: Vec::new(),
            table_cols: Vec::new(),
            table_source_row: None,
            table_footing: Vec::new(),
            heading_source: None,
            text_ink: (0.0, 0.0),
            spacing: Default::default(),
            grid: None,
            hyphenated: false,
            right_protrusion: 0.0,
            segs: fitted
                .segments
                .into_iter()
                .map(|(_, segment)| segment)
                .collect(),
            page_break_before: false,
            image: None,
        })
        .collect();
    if let Some(last) = lines.last_mut() {
        last.gap_after = gap_after;
    }
    Ok(lines)
}

/// Final clusters retain logical source order and their independently resolved
/// visual positions. Callers own physical paragraph/cell alignment.
pub(super) struct FittedLine {
    pub(super) segments: Vec<(usize, Seg)>,
    pub(super) width: f32,
}

/// Only geometric failure admits a wider TOC retry. Font, script and work
/// budget errors remain transactional refusals at the original source.
pub(super) enum FitError {
    ClusterExceedsMeasure,
    Invalid(String),
}

impl From<String> for FitError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

impl FitError {
    pub(super) fn message(self) -> String {
        match self {
            Self::ClusterExceedsMeasure => {
                failure("a single shaped cluster exceeds its available measure")
            }
            Self::Invalid(reason) => reason,
        }
    }
}

/// Keep the table's greedy packing policy, using the same word/cluster items
/// as prose. The shared final fitting pass checks the actual contextual glyphs
/// after every break, so neither Arabic joining nor a ligature/mark cluster is
/// approximated by independently shaped source fragments.
pub(super) fn cell_layout(
    source: &Source,
    paragraph: &BidiParagraph<'_>,
    width: f32,
    size: f32,
    cx: ShapingCx<'_>,
    budget: &mut ShapeBudget,
) -> std::result::Result<Vec<FittedLine>, FitError> {
    if !width.is_finite() || width <= 0.0 {
        return Err(failure("a wrapped line needs a finite positive measure").into());
    }
    let items = build(source, paragraph, width, size, cx, budget)?;
    let mut ranges = Vec::new();
    let mut start = None;
    let mut end = 0;
    let mut advance = 0.0;
    let mut pending = 0.0;
    for (item, source) in items.values.iter().zip(&items.sources) {
        match (item, source) {
            (ParagraphItem::Box(item), Some(range)) => {
                let next = item.width.to_points_f32();
                if start.is_some()
                    && advance + pending + next > width + VERIFY_OVERSHOOT_TOLERANCE_PT
                {
                    if let Some(start) = start.take() {
                        ranges.push(start..end);
                    }
                    advance = 0.0;
                    pending = 0.0;
                }
                start.get_or_insert(range.start);
                end = range.end;
                advance += pending + next;
                pending = 0.0;
            }
            (ParagraphItem::Glue(glue), _) => pending += glue.width.to_points_f32(),
            (ParagraphItem::Penalty(penalty), _) if penalty.penalty == FORCED_BREAK_PENALTY => {
                if let Some(start) = start.take() {
                    ranges.push(start..end);
                }
                advance = 0.0;
                pending = 0.0;
            }
            _ => {}
        }
    }
    if let Some(start) = start {
        ranges.push(start..end);
    }
    fit_ranges(
        source,
        paragraph,
        ranges,
        &items.boundaries,
        0.0,
        width,
        size,
        false,
        false,
        cx,
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
fn fit_ranges(
    source: &Source,
    paragraph: &BidiParagraph<'_>,
    ranges: Vec<Range<usize>>,
    boundaries: &BTreeSet<usize>,
    left: f32,
    width: f32,
    size: f32,
    justify: bool,
    align_right: bool,
    cx: ShapingCx<'_>,
    budget: &mut ShapeBudget,
) -> std::result::Result<Vec<FittedLine>, FitError> {
    let mut lines = Vec::new();
    let paragraph_end = source.text.trim_end_matches(' ').len();
    let mut source_cursor = 0;
    for range in ranges {
        while source.text.as_bytes().get(source_cursor) == Some(&b' ') {
            source_cursor += 1;
        }
        if range.start != source_cursor {
            return Err(failure("line breaking changed the retained logical source").into());
        }
        source_cursor = range.end;
        let mut start = range.start;
        while start < range.end {
            while source.text.as_bytes().get(start) == Some(&b' ') {
                start += 1;
            }
            if start >= range.end {
                break;
            }
            let mut end = range.end;
            let mut clusters = shape_line(source, paragraph, start..end, size, cx, budget)?;
            loop {
                let natural = clusters
                    .iter()
                    .map(|(_, segment)| segment.width)
                    .sum::<f32>();
                if natural <= width + VERIFY_OVERSHOOT_TOLERANCE_PT {
                    break;
                }
                // Read advances in logical order to find a strictly smaller
                // source prefix. Intersect original word clusters with the
                // final run's clusters: a retry never cuts either grouping.
                let mut logical: Vec<_> = clusters.iter().collect();
                logical.sort_by_key(|(at, _)| *at);
                let mut advance = 0.0;
                let mut candidate = None;
                let mut word_end = None;
                for (at, segment) in logical {
                    if segment.text == " " && *at > start && candidate.is_some() {
                        word_end = Some(*at);
                    }
                    advance += segment.width;
                    if advance > width + VERIFY_OVERSHOOT_TOLERANCE_PT {
                        break;
                    }
                    let next = *at + segment.text.len();
                    if next < end && boundaries.contains(&next) {
                        candidate = Some(next);
                    }
                }
                end = word_end
                    .or(candidate)
                    .filter(|&at| at > start)
                    .ok_or(FitError::ClusterExceedsMeasure)?;
                while source.text.as_bytes().get(end.saturating_sub(1)) == Some(&b' ') {
                    end -= 1;
                }
                clusters = shape_line(source, paragraph, start..end, size, cx, budget)?;
            }
            let natural = clusters
                .iter()
                .map(|(_, segment)| segment.width)
                .sum::<f32>();
            let spaces = clusters
                .iter()
                .filter(|(_, segment)| segment.text == " ")
                .count();
            let extra = if justify
                && end != paragraph_end
                && spaces > 0
                && !source.hard_breaks.contains(&end)
            {
                let gap = (width - natural) / spaces as f32;
                let smallest = clusters
                    .iter()
                    .filter(|(_, segment)| segment.text == " ")
                    .map(|(_, segment)| segment.width)
                    .reduce(f32::min)
                    .unwrap_or(0.0);
                if gap >= -smallest / 3.0 && gap <= 2.0 * smallest {
                    gap
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let occupied = natural + extra * spaces as f32;
            let mut x = if align_right {
                left + width - occupied
            } else {
                left
            };
            for (_, segment) in &mut clusters {
                segment.x = x;
                if segment.text == " " {
                    segment.width += extra;
                }
                x += segment.width;
            }
            clusters.sort_by_key(|(at, _)| *at);
            lines.push(FittedLine {
                segments: clusters,
                width: occupied,
            });
            start = end;
        }
    }
    if !source.text[source_cursor..].chars().all(|ch| ch == ' ') {
        return Err(failure("line layout did not consume the complete logical paragraph").into());
    }
    Ok(lines)
}
