//! Resolve paragraph context once, then reorder each chosen physical line.

use super::{
    BidiLine, Direction, DirectionalSpan, Font, FontId, FontOrigin, LineError, MAX_LINE_RUNS,
    MAX_LINE_SCALARS, ShapeBudget, reorder_spans, resolve_spans,
};
use std::ops::Range;

/// Admission bounds apply before retaining resolved paragraph state. Per-line
/// shaping retains the narrower `MAX_LINE_SCALARS` and `MAX_LINE_RUNS` bounds.
pub const MAX_PARAGRAPH_SCALARS: usize = 65_536;
pub const MAX_PARAGRAPH_RUNS: usize = 4096;

/// Borrowed paragraph with resolved directional context in logical order.
///
/// Resolve once before measuring or wrapping. Calling the single-line resolver
/// independently after each wrap loses preceding Arabic context for numbers,
/// neutral resolution and bracket pairs spanning lines. This type keeps those
/// decisions, resetting only each line's trailing whitespace (Unicode L1) and
/// applying visual reordering (L2) after the caller chooses a range.
///
/// The admitted repertoire matches `directional_spans`. Explicit controls,
/// tabs, line/paragraph separators and other scripts are refused. The caller
/// separates paragraphs and chooses valid shaping-cluster line boundaries.
#[derive(Clone, Debug)]
pub struct BidiParagraph<'a> {
    text: &'a str,
    direction: Direction,
    logical: Vec<DirectionalSpan>,
    scripts: Vec<(DirectionalSpan, [u8; 4])>,
    /// Scalar boundaries, including the end, as (UTF-8, UTF-16) offsets.
    boundaries: Vec<(usize, usize)>,
}

impl<'a> BidiParagraph<'a> {
    pub fn new(text: &'a str, direction: Direction) -> Result<Self, LineError> {
        let logical = resolve_spans(text, direction, MAX_PARAGRAPH_SCALARS, MAX_PARAGRAPH_RUNS)?;
        let scripts = super::itemize_spans(text, logical.clone(), MAX_PARAGRAPH_RUNS)?;
        let mut boundaries = Vec::new();
        let mut units = 0;
        for (byte, scalar) in text.char_indices() {
            boundaries.push((byte, units));
            units += scalar.len_utf16();
        }
        boundaries.push((text.len(), units));
        Ok(Self {
            text,
            direction,
            logical,
            scripts,
            boundaries,
        })
    }

    /// Infer the base from the first admitted strong character, defaulting to
    /// LTR if there is none. Complete admission still precedes a returned plan.
    pub fn with_auto_direction(text: &'a str) -> Result<Self, LineError> {
        let direction = text
            .chars()
            .take(MAX_PARAGRAPH_SCALARS + 1)
            .find_map(|scalar| match scalar {
                '\u{61b}' | '\u{61f}' | '\u{620}'..='\u{64a}' => Some(Direction::RightToLeft),
                'A'..='Z'
                | 'a'..='z'
                | '\u{c0}'..='\u{d6}'
                | '\u{d8}'..='\u{f6}'
                | '\u{f8}'..='\u{24f}' => Some(Direction::LeftToRight),
                _ => None,
            })
            .unwrap_or(Direction::LeftToRight);
        Self::new(text, direction)
    }

    #[must_use]
    pub fn text(&self) -> &'a str {
        self.text
    }

    #[must_use]
    pub fn base_direction(&self) -> Direction {
        self.direction
    }

    /// Whole-paragraph embedding levels in logical source order, before the
    /// per-line whitespace reset. Useful for measuring contextual fragments.
    #[must_use]
    pub fn logical_spans(&self) -> &[DirectionalSpan] {
        &self.logical
    }

    fn indices(&self, range: &Range<usize>) -> Result<Range<usize>, LineError> {
        if range.start > range.end {
            return Err(LineError::InvalidRange);
        }
        let start = self
            .boundaries
            .binary_search_by_key(&range.start, |b| b.0)
            .map_err(|_| LineError::InvalidRange)?;
        let end = self
            .boundaries
            .binary_search_by_key(&range.end, |b| b.0)
            .map_err(|_| LineError::InvalidRange)?;
        if end - start > MAX_LINE_SCALARS {
            return Err(LineError::BudgetExceeded);
        }
        Ok(start..end)
    }

    /// Directional spans for one selected physical line in left-to-right paint
    /// order. Source byte/UTF-16 coordinates remain paragraph-relative.
    pub fn visual_spans(&self, range: Range<usize>) -> Result<Vec<DirectionalSpan>, LineError> {
        let indices = self.indices(&range)?;
        // Only U+0020 has original type WS in the admitted repertoire. Do not
        // reset punctuation or numerals merely because their resolved type was
        // neutral. The trailing run may cut across several paragraph spans.
        let mut trailing = indices.end;
        while trailing > indices.start
            && self.text.as_bytes()[self.boundaries[trailing - 1].0] == b' '
        {
            trailing -= 1;
        }
        let trailing_byte = self.boundaries[trailing].0;
        let base_level = u8::from(self.direction == Direction::RightToLeft);
        let mut result: Vec<DirectionalSpan> = Vec::new();
        let mut append = |start: usize, end: usize, level: u8| -> Result<(), LineError> {
            if start == end {
                return Ok(());
            }
            let units = |byte| {
                self.boundaries
                    .binary_search_by_key(&byte, |b| b.0)
                    .map(|index| self.boundaries[index].1)
                    .map_err(|_| LineError::InvalidRange)
            };
            let end_units = units(end)?;
            if let Some(last) = result.last_mut().filter(|last| last.level == level) {
                last.byte_range.end = end;
                last.utf16_range.end = end_units;
            } else {
                if result.len() == MAX_LINE_RUNS {
                    return Err(LineError::BudgetExceeded);
                }
                result.push(DirectionalSpan {
                    byte_range: start..end,
                    utf16_range: units(start)?..end_units,
                    level,
                });
            }
            Ok(())
        };
        let first = self
            .logical
            .partition_point(|span| span.byte_range.end <= range.start);
        for span in &self.logical[first..] {
            if span.byte_range.start >= range.end {
                break;
            }
            let start = span.byte_range.start.max(range.start);
            let end = span.byte_range.end.min(range.end);
            append(start, end.min(trailing_byte).max(start), span.level)?;
            append(start.max(trailing_byte).min(end), end, base_level)?;
        }
        reorder_spans(&mut result);
        Ok(result)
    }

    /// Visual directional spans split where their OpenType script changes.
    /// Each script is `latn` or `arab`, including LTR Arabic-Indic numerals.
    pub fn shaping_spans(
        &self,
        range: Range<usize>,
    ) -> Result<Vec<(DirectionalSpan, [u8; 4])>, LineError> {
        let mut result: Vec<(DirectionalSpan, [u8; 4])> = Vec::new();
        for visual in self.visual_spans(range)? {
            let first = self
                .scripts
                .partition_point(|(span, _)| span.byte_range.end <= visual.byte_range.start);
            for (logical, inherited) in &self.scripts[first..] {
                if logical.byte_range.start >= visual.byte_range.end {
                    break;
                }
                let start = logical.byte_range.start.max(visual.byte_range.start);
                let end = logical.byte_range.end.min(visual.byte_range.end);
                // Retain the paragraph's script assignment, including common
                // digits/punctuation before its first definite script. Only L1
                // whitespace whose level actually changed takes the new base
                // direction's default script.
                let script = if logical.level == visual.level {
                    *inherited
                } else if visual.direction() == Direction::RightToLeft {
                    *b"arab"
                } else {
                    *b"latn"
                };
                let units = |byte| {
                    self.boundaries
                        .binary_search_by_key(&byte, |b| b.0)
                        .map(|i| self.boundaries[i].1)
                        .map_err(|_| LineError::InvalidRange)
                };
                let unit_end = units(end)?;
                if let Some((last, _)) = result.last_mut().filter(|(last, previous)| {
                    *previous == script
                        && last.level == visual.level
                        && last.byte_range.end == start
                }) {
                    last.byte_range.end = end;
                    last.utf16_range.end = unit_end;
                } else {
                    if result.len() == MAX_LINE_RUNS {
                        return Err(LineError::BudgetExceeded);
                    }
                    result.push((
                        DirectionalSpan {
                            byte_range: start..end,
                            utf16_range: units(start)?..unit_end,
                            level: visual.level,
                        },
                        script,
                    ));
                }
            }
        }
        Ok(result)
    }

    /// Shape one physical line with a single face. The result's source spans,
    /// carets and selections address the original paragraph, including for an
    /// empty line at a nonzero offset. Widths/origins remain line-local.
    pub fn shape_line(
        &self,
        font: &Font,
        range: Range<usize>,
        font_id: FontId,
        font_origin: FontOrigin,
        font_size: f32,
    ) -> Result<BidiLine, LineError> {
        self.shape_line_budgeted(
            font,
            range,
            font_id,
            font_origin,
            font_size,
            &mut ShapeBudget::new(),
        )
    }

    /// The caller can share OpenType work allowance across all output lines or
    /// speculative line-fit attempts. An exhausted allowance is never reset.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_line_budgeted(
        &self,
        font: &Font,
        range: Range<usize>,
        font_id: FontId,
        font_origin: FontOrigin,
        font_size: f32,
        budget: &mut ShapeBudget,
    ) -> Result<BidiLine, LineError> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(LineError::InvalidGeometry);
        }
        let indices = self.indices(&range)?;
        let units = self.boundaries[indices.start].1..self.boundaries[indices.end].1;
        let spans = self.shaping_spans(range.clone())?;
        BidiLine::shape_spans(
            font,
            self.text,
            range,
            units,
            spans,
            font_id,
            font_origin,
            font_size,
            budget,
        )
    }
}
