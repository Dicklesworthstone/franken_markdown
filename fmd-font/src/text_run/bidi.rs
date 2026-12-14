//! One horizontal paragraph on one physical line, with an explicit base
//! direction. This profile admits Latin and basic Arabic letters, attached
//! marks, ASCII/Arabic-Indic digits, spaces and ASCII punctuation. Paired
//! parentheses, square brackets and braces follow Unicode's bracket rules;
//! odd-level punctuation uses mirrored glyphs while retaining source text.
//! Refuse controls and other scripts before emitting any runs.
//! This is a bounded subset of Unicode bidi, without explicit embeddings,
//! isolates, normalization, wrapping or font fallback.

use super::{
    CaretAffinity, CaretPosition, Direction, FontId, FontOrigin, HitTestResult, OwnedTextRun,
    SelectionRect, TextRunContext,
};
use crate::Font;
use crate::shaping::{ShapeBudget, ShapeError, ShapeOptions};
use std::ops::Range;

mod paragraph;
pub use paragraph::{BidiParagraph, MAX_PARAGRAPH_RUNS, MAX_PARAGRAPH_SCALARS};

/// The directional and OpenType budgets apply to the whole input line.
pub const MAX_LINE_SCALARS: usize = 4096;
pub const MAX_LINE_RUNS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineError {
    /// Byte offset in the original line, before visual reordering.
    Unsupported {
        byte: usize,
        scalar: char,
    },
    BudgetExceeded,
    /// Shaping text offsets are relative to the whole logical line.
    Shape(ShapeError),
    InvalidGeometry,
    /// A requested line lies outside its paragraph or splits a UTF-8 scalar.
    InvalidRange,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported { byte, scalar } => {
                write!(
                    f,
                    "unsupported bidi scalar U+{:04X} at byte {byte}",
                    *scalar as u32
                )
            }
            Self::BudgetExceeded => f.write_str("bidirectional line exceeds the layout budget"),
            Self::Shape(e) => e.fmt(f),
            Self::InvalidGeometry => f.write_str("invalid bidirectional line geometry"),
            Self::InvalidRange => f.write_str("invalid bidirectional line source range"),
        }
    }
}

impl std::error::Error for LineError {}

/// A range of equal embedding level. `directional_spans` returns maximal
/// ranges; shaped runs may split an even-level range at a script transition.
/// Offsets always address the original logical text, including visual order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectionalSpan {
    pub byte_range: Range<usize>,
    pub utf16_range: Range<usize>,
    pub level: u8,
}

impl DirectionalSpan {
    #[must_use]
    pub fn direction(&self) -> Direction {
        if self.level % 2 == 1 {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    L,
    R,
    Al,
    En,
    An,
    Es,
    Et,
    Cs,
    Neutral,
}

fn classify(
    byte: usize,
    scalar: char,
    previous: Option<Class>,
    previous_scalar: Option<char>,
) -> Result<Class, LineError> {
    use Class::*;
    Ok(match scalar {
        'A'..='Z'
        | 'a'..='z'
        | '\u{c0}'..='\u{d6}'
        | '\u{d8}'..='\u{f6}'
        | '\u{f8}'..='\u{24f}' => L,
        '\u{61b}' | '\u{61f}' | '\u{620}'..='\u{64a}' => Al,
        // W1. Marks remain in their base's OpenType shaping context.
        '\u{300}'..='\u{36f}' if previous == Some(L) => L,
        '\u{64b}'..='\u{65f}' | '\u{670}'
            if previous == Some(Al)
                && previous_scalar
                    .is_some_and(|ch| matches!(ch, '\u{620}'..='\u{65f}' | '\u{670}')) =>
        {
            Al
        }
        '0'..='9' => En,
        '\u{660}'..='\u{669}' => An,
        '+' | '-' => Es,
        '#' | '$' | '%' => Et,
        ',' | '.' | '/' | ':' | '\u{60c}' => Cs,
        ' ' | '!' | '"' | '&' | '\'' | '(' | ')' | '*' | ';' | '<' | '=' | '>' | '?' | '@'
        | '[' | '\\' | ']' | '^' | '_' | '`' | '{' | '|' | '}' | '~' => Neutral,
        _ => return Err(LineError::Unsupported { byte, scalar }),
    })
}

fn weak(classes: &mut [Class], base: Class) {
    use Class::*;
    // W2 and W3. Keep the original strong type until all following
    // European digits have been resolved.
    let mut strong = base;
    for c in classes.iter_mut() {
        if matches!(*c, L | Al) {
            strong = *c;
        }
        if *c == En && strong == Al {
            *c = An;
        }
        if *c == Al {
            *c = R;
        }
    }
    // W4. Only a single separator can join a pair of numbers.
    for i in 1..classes.len().saturating_sub(1) {
        classes[i] = match (classes[i - 1], classes[i], classes[i + 1]) {
            (En, Cs | Es, En) => En,
            (An, Cs, An) => An,
            (_, c, _) => c,
        };
    }
    // W5. Scan each terminator group once, including leading currency
    // signs and trailing percentages.
    let mut i = 0;
    while i < classes.len() {
        if classes[i] != Et {
            i += 1;
            continue;
        }
        let start = i;
        while classes.get(i) == Some(&Et) {
            i += 1;
        }
        if (start != 0 && classes[start - 1] == En) || classes.get(i) == Some(&En) {
            classes[start..i].fill(En);
        }
    }
    // W6 and W7.
    strong = base;
    for c in classes {
        match *c {
            L | R => strong = *c,
            Es | Et | Cs => *c = Neutral,
            En if strong == L => *c = L,
            _ => {}
        }
    }
}

fn strong(class: Class) -> Option<Class> {
    match class {
        Class::L => Some(Class::L),
        Class::R | Class::En | Class::An => Some(Class::R),
        _ => None,
    }
}

fn brackets(text: &str, classes: &mut [Class], base: Class) {
    // Unicode 17 UAX #9 BD16. Only ()[]{} have Bidi_Paired_Bracket_Type
    // in the admitted ASCII repertoire. <> mirror under L4 but are not pairs.
    // All source is one isolating run sequence because controls are refused.
    let mut stack = Vec::with_capacity(63);
    let mut pairs = Vec::new();
    for (index, scalar) in text.chars().enumerate() {
        if classes[index] != Class::Neutral {
            continue;
        }
        let closing = match scalar {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(closing) = closing {
            // BD16 discards ALL pairings on the 64th unmatched opener.
            // Resolve only after collecting pairs, so no partial N0 survives.
            if stack.len() == 63 {
                return;
            }
            stack.push((closing, index));
        } else if matches!(scalar, ')' | ']' | '}')
            && let Some(found) = stack.iter().rposition(|&(close, _)| close == scalar)
        {
            pairs.push((stack[found].1, index));
            stack.truncate(found);
        }
    }
    pairs.sort_unstable_by_key(|&(open, _)| open);
    // N0 visits outer openers before their nested pairs. The preceding strong
    // context advances only once, and sees already-resolved opening brackets.
    // Interior scans are bounded by the 63-level nesting limit.
    let mut before = base;
    let mut cursor = 0;
    for (open, close) in pairs {
        for &class in &classes[cursor..open] {
            if let Some(direction) = strong(class) {
                before = direction;
            }
        }
        cursor = open;
        let mut opposite = false;
        let mut same = false;
        for &class in &classes[open + 1..close] {
            if let Some(direction) = strong(class) {
                if direction == base {
                    same = true;
                    break;
                }
                opposite = true;
            }
        }
        let resolved = if same {
            base
        } else if opposite {
            before
        } else {
            continue;
        };
        classes[open] = resolved;
        classes[close] = resolved;
        // The profile admits marks only after letters, so NSMs immediately
        // following a bracket have already failed admission in classify().
    }
}

/// Resolve supported single-line text to spans in left-to-right paint order.
/// The result is independent of font coverage and can drive a caller's own
/// shaping service. Unsupported source and over-budget lines fail atomically.
pub fn directional_spans(
    text: &str,
    direction: Direction,
) -> Result<Vec<DirectionalSpan>, LineError> {
    let mut spans = resolve_spans(text, direction, MAX_LINE_SCALARS, MAX_LINE_RUNS)?;
    reorder_spans(&mut spans);
    Ok(spans)
}

fn resolve_spans(
    text: &str,
    direction: Direction,
    max_scalars: usize,
    max_runs: usize,
) -> Result<Vec<DirectionalSpan>, LineError> {
    use Class::*;
    let base = if direction == Direction::RightToLeft {
        R
    } else {
        L
    };
    let mut classes = Vec::new();
    let mut previous_scalar = None;
    for (byte, scalar) in text.char_indices() {
        if classes.len() == max_scalars {
            return Err(LineError::BudgetExceeded);
        }
        classes.push(classify(
            byte,
            scalar,
            classes.last().copied(),
            previous_scalar,
        )?);
        previous_scalar = Some(scalar);
    }
    weak(&mut classes, base);
    brackets(text, &mut classes, base);
    // N1 and N2. Numbers act like R on either side of neutral sequences.
    // Resolve the whole paragraph before wrapping. Its ending sentinel is
    // the paragraph direction; physical lines apply L1 separately.
    let mut before = base;
    let mut start = 0;
    for i in 0..=classes.len() {
        let next = classes.get(i).copied().unwrap_or(base);
        if next != Neutral {
            let after = if next == L { L } else { R };
            classes[start..i].fill(if before == after { before } else { base });
            before = after;
            start = i + 1;
        }
    }
    // I1 and I2. No explicit levels are admitted, hence the maximum is 2.
    let mut spans: Vec<DirectionalSpan> = Vec::new();
    let mut utf16 = 0;
    for ((byte, scalar), class) in text.char_indices().zip(classes) {
        let level = match (base, class) {
            (_, R) => 1,
            (L, L) => 0,
            _ => 2,
        };
        let end = byte + scalar.len_utf8();
        let units = utf16 + scalar.len_utf16();
        if let Some(last) = spans.last_mut().filter(|last| last.level == level) {
            last.byte_range.end = end;
            last.utf16_range.end = units;
        } else {
            if spans.len() == max_runs {
                return Err(LineError::BudgetExceeded);
            }
            spans.push(DirectionalSpan {
                byte_range: byte..end,
                utf16_range: utf16..units,
                level,
            });
        }
        utf16 = units;
    }
    Ok(spans)
}

fn reorder_spans(spans: &mut [DirectionalSpan]) {
    // L2 at span granularity. Level-2 runs are already maximal, and the
    // shaper itself handles the visual glyph order within each span.
    for group in spans.split_mut(|s| s.level == 0) {
        group.reverse();
    }
}

fn shaping_spans(
    text: &str,
    spans: Vec<DirectionalSpan>,
) -> Result<Vec<(DirectionalSpan, [u8; 4])>, LineError> {
    itemize_spans(text, spans, MAX_LINE_RUNS)
}

fn itemize_spans(
    text: &str,
    spans: Vec<DirectionalSpan>,
    max_runs: usize,
) -> Result<Vec<(DirectionalSpan, [u8; 4])>, LineError> {
    let mut result = Vec::with_capacity(spans.len());
    let mut push = |span, script| {
        if result.len() == max_runs {
            return Err(LineError::BudgetExceeded);
        }
        result.push((span, script));
        Ok(())
    };
    for span in spans {
        if span.direction() == Direction::RightToLeft {
            push(span, *b"arab")?;
            continue;
        }
        // Latin and Arabic numbers can share level 2 in an RTL paragraph.
        // Itemize their actual scripts without changing their visual order.
        // Common punctuation inherits the preceding script; a leading common
        // prefix inherits the first definite script (Latin if there is none).
        let mut script = None;
        let mut start = span.byte_range.start;
        let mut first_unit = span.utf16_range.start;
        let mut unit = first_unit;
        for (relative, scalar) in text[span.byte_range.clone()].char_indices() {
            let next = match scalar {
                '\u{60c}' | '\u{660}'..='\u{669}' => Some(*b"arab"),
                'A'..='Z'
                | 'a'..='z'
                | '\u{c0}'..='\u{d6}'
                | '\u{d8}'..='\u{f6}'
                | '\u{f8}'..='\u{24f}'
                | '\u{300}'..='\u{36f}' => Some(*b"latn"),
                _ => None,
            };
            if let Some(next) = next {
                if let Some(previous) = script.filter(|&previous| previous != next) {
                    let end = span.byte_range.start + relative;
                    push(
                        DirectionalSpan {
                            byte_range: start..end,
                            utf16_range: first_unit..unit,
                            level: span.level,
                        },
                        previous,
                    )?;
                    start = end;
                    first_unit = unit;
                }
                script = Some(next);
            }
            unit += scalar.len_utf16();
        }
        push(
            DirectionalSpan {
                byte_range: start..span.byte_range.end,
                utf16_range: first_unit..span.utf16_range.end,
                level: span.level,
            },
            script.unwrap_or(*b"latn"),
        )?;
    }
    Ok(result)
}

/// One positioned run. Its glyph and cluster indices remain run-local, as
/// do its own carets. Add the origin once when painting.
#[derive(Clone, Debug, PartialEq)]
pub struct BidiRun {
    pub span: DirectionalSpan,
    pub run: OwnedTextRun,
    pub origin_x: f32,
    /// Logical cluster index of this run's first logical cluster in the line.
    pub first_cluster: usize,
}

impl BidiRun {
    fn place(&self, mut caret: CaretPosition) -> CaretPosition {
        caret.byte_offset += self.span.byte_range.start;
        caret.utf16_offset += self.span.utf16_range.start;
        caret.visual_x += self.origin_x;
        caret
    }
}

/// An immutable line snapshot. Paint the individual runs in visual order,
/// and use the line's queries for original byte/UTF-16 and selection mapping.
#[derive(Clone, Debug, PartialEq)]
pub struct BidiLine {
    visual: Vec<BidiRun>,
    logical: Vec<usize>,
    advance: f32,
    bytes: Range<usize>,
    utf16: Range<usize>,
}

impl BidiLine {
    /// Shape a single line with one face and the default OpenType features.
    /// Direction selects the paragraph base. Script and run direction follow
    /// resolved embedding levels. Native font fallback is never implicit.
    pub fn shape(
        font: &Font,
        text: &str,
        direction: Direction,
        font_id: FontId,
        font_origin: FontOrigin,
        font_size: f32,
    ) -> Result<Self, LineError> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(LineError::InvalidGeometry);
        }
        let spans = shaping_spans(text, directional_spans(text, direction)?)?;
        Self::shape_spans(
            font,
            text,
            0..text.len(),
            0..text.encode_utf16().count(),
            spans,
            font_id,
            font_origin,
            font_size,
            &mut ShapeBudget::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_spans(
        font: &Font,
        text: &str,
        bytes: Range<usize>,
        utf16: Range<usize>,
        spans: Vec<(DirectionalSpan, [u8; 4])>,
        font_id: FontId,
        font_origin: FontOrigin,
        font_size: f32,
        budget: &mut ShapeBudget,
    ) -> Result<Self, LineError> {
        let mut visual = Vec::with_capacity(spans.len());
        let mut pen = 0.0;
        for (span, script) in spans {
            let direction = span.direction();
            let options = ShapeOptions {
                direction,
                script,
                ..ShapeOptions::default()
            };
            let shaped = font
                .shape_budgeted(&text[span.byte_range.clone()], &options, budget)
                .map_err(|mut e| {
                    if let Some(byte) = &mut e.text_offset {
                        *byte += span.byte_range.start;
                    }
                    LineError::Shape(e)
                })?;
            let context = TextRunContext {
                font_id,
                font_size,
                font_origin,
                direction,
                script: options.script,
                language: options.language,
            };
            let scale = font_size / f32::from(font.units_per_em);
            let run = OwnedTextRun::from_shaped_run(context, &shaped, scale)
                .map_err(|_| LineError::InvalidGeometry)?;
            let end = pen + run.total_advance;
            if !end.is_finite() || (run.total_advance > 0.0 && end == pen) {
                return Err(LineError::InvalidGeometry);
            }
            visual.push(BidiRun {
                span,
                run,
                origin_x: pen,
                first_cluster: 0,
            });
            pen = end;
        }
        let mut logical: Vec<_> = (0..visual.len()).collect();
        logical.sort_unstable_by_key(|&i| visual[i].span.byte_range.start);
        let mut first_cluster = 0;
        for &i in &logical {
            visual[i].first_cluster = first_cluster;
            first_cluster += visual[i].run.clusters.len();
        }
        Ok(Self {
            visual,
            logical,
            advance: pen,
            bytes,
            utf16,
        })
    }

    /// Original source byte interval. Paragraph-shaped lines retain absolute
    /// paragraph offsets; standalone `shape` starts at zero.
    #[must_use]
    pub fn byte_range(&self) -> Range<usize> {
        self.bytes.clone()
    }

    /// Original source UTF-16 interval, with the same origin as `byte_range`.
    #[must_use]
    pub fn utf16_range(&self) -> Range<usize> {
        self.utf16.clone()
    }

    fn empty_caret(&self, affinity: CaretAffinity) -> CaretPosition {
        CaretPosition {
            byte_offset: self.bytes.start,
            utf16_offset: self.utf16.start,
            ..super::interaction::empty_caret(affinity)
        }
    }

    /// Paint order, from the left edge. Each run preserves its source span.
    #[must_use]
    pub fn visual_runs(&self) -> &[BidiRun] {
        &self.visual
    }

    #[must_use]
    pub fn total_advance(&self) -> f32 {
        self.advance
    }

    fn find(&self, offset: usize, affinity: CaretAffinity, utf16: bool) -> Option<&BidiRun> {
        let next = self.logical.partition_point(|&i| {
            let s = &self.visual[i].span;
            let end = if utf16 {
                s.utf16_range.end
            } else {
                s.byte_range.end
            };
            end < offset || (end == offset && affinity == CaretAffinity::Leading)
        });
        let &i = self.logical.get(next).or_else(|| self.logical.last())?;
        self.visual.get(i)
    }

    /// A shared logical offset can have two distinct visual locations.
    /// Leading chooses the following cluster, trailing the preceding one.
    #[must_use]
    pub fn caret_at_byte(&self, byte: usize, affinity: CaretAffinity) -> Option<CaretPosition> {
        if self.visual.is_empty() && byte == self.bytes.start {
            return Some(self.empty_caret(affinity));
        }
        let part = self.find(byte, affinity, false)?;
        let caret = part
            .run
            .caret_at_byte(byte.checked_sub(part.span.byte_range.start)?, affinity)?;
        Some(part.place(caret))
    }

    #[must_use]
    pub fn caret_at_utf16(&self, unit: usize, affinity: CaretAffinity) -> Option<CaretPosition> {
        if self.visual.is_empty() && unit == self.utf16.start {
            return Some(self.empty_caret(affinity));
        }
        let part = self.find(unit, affinity, true)?;
        let caret = part
            .run
            .caret_at_utf16(unit.checked_sub(part.span.utf16_range.start)?, affinity)?;
        Some(part.place(caret))
    }

    /// Return a line-relative hit. At a shared visual edge the left-hand
    /// run wins. Preserve the returned affinity to resolve the same source
    /// position through a subsequent logical caret query.
    #[must_use]
    pub fn hit_test(&self, x: f32) -> HitTestResult {
        let i = if x.is_nan() {
            self.logical.first().copied().unwrap_or(0)
        } else {
            self.visual
                .partition_point(|p| p.origin_x + p.run.total_advance < x)
        };
        let Some(part) = self.visual.get(i).or_else(|| self.visual.last()) else {
            return HitTestResult {
                cluster_index: 0,
                caret: self.empty_caret(CaretAffinity::Leading),
                is_exact: false,
            };
        };
        let local = part.run.hit_test(x - part.origin_x);
        HitTestResult {
            cluster_index: part.first_cluster + local.cluster_index,
            caret: part.place(local.caret),
            is_exact: x > 0.0
                && x < self.advance
                && (local.is_exact
                    || (x == part.origin_x + part.run.total_advance
                        && part.run.total_advance > 0.0)),
        }
    }

    /// Step one distinct cluster edge to the right (LeftToRight) or left
    /// (RightToLeft). At a shared x, return the edge of the cluster crossed.
    /// Invalid source positions and movement beyond the line return None.
    #[must_use]
    pub fn move_visual(
        &self,
        byte: usize,
        affinity: CaretAffinity,
        direction: Direction,
    ) -> Option<CaretPosition> {
        let x = self.caret_at_byte(byte, affinity)?.visual_x;
        let right = direction == Direction::LeftToRight;
        let mut best: Option<CaretPosition> = None;
        for part in &self.visual {
            let trailing = right == (part.run.context.direction == Direction::LeftToRight);
            let side = if trailing {
                CaretAffinity::Trailing
            } else {
                CaretAffinity::Leading
            };
            for cluster in &part.run.clusters {
                let end = part.origin_x
                    + if right {
                        cluster.x_end
                    } else {
                        cluster.x_start
                    };
                if (right && end > x && best.is_none_or(|c| end < c.visual_x))
                    || (!right && end < x && best.is_none_or(|c| end > c.visual_x))
                {
                    best = Some(part.place(super::interaction::edge(&part.run, cluster, side)?));
                }
            }
        }
        best
    }

    /// Select a logical source range, covering incident clusters completely.
    /// The returned rectangles are ordered by x, which may split a single
    /// source range across multiple visually separated selections.
    #[must_use]
    pub fn selection_rects(&self, bytes: Range<usize>, y: f32, height: f32) -> Vec<SelectionRect> {
        if bytes.start >= bytes.end
            || self
                .caret_at_byte(bytes.start, CaretAffinity::Leading)
                .is_none()
            || self
                .caret_at_byte(bytes.end, CaretAffinity::Trailing)
                .is_none()
            || !y.is_finite()
            || !height.is_finite()
            || !(y + height).is_finite()
            || height <= 0.0
        {
            return Vec::new();
        }
        let mut spans: Vec<(f32, f32)> = Vec::new();
        for part in &self.visual {
            let range = &part.span.byte_range;
            if range.start >= bytes.end || range.end <= bytes.start {
                continue;
            }
            // Logical clusters within a directional run are monotone in x.
            // Two edge lookups cover its entire selection, even across marks.
            let start = bytes.start.saturating_sub(range.start);
            let end = bytes.end.min(range.end) - range.start;
            let (Some(a), Some(b)) = (
                part.run.caret_at_byte(start, CaretAffinity::Leading),
                part.run.caret_at_byte(end, CaretAffinity::Trailing),
            ) else {
                return Vec::new();
            };
            let left = part.origin_x + a.visual_x.min(b.visual_x);
            let right = part.origin_x + a.visual_x.max(b.visual_x);
            if right == left {
                continue;
            }
            if let Some(last) = spans.last_mut().filter(|last| last.1 >= left) {
                last.1 = last.1.max(right);
            } else {
                spans.push((left, right));
            }
        }
        spans
            .into_iter()
            .map(|(x, end)| SelectionRect {
                x,
                y,
                height,
                width: end - x,
            })
            .collect()
    }
}
