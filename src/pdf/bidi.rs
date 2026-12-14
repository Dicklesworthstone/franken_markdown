//! Paragraph-resolved Arabic and mixed Latin/Arabic PDF text.
//!
//! Ordinary Latin keeps the historical path. Directional text resolves its
//! complete logical source before wrapping or fitting, then retains each final
//! cluster's real glyphs and visual position through subsetting and painting.

use super::*;
use crate::text::shaping::{Direction, ShapeBudget, ShapeOptions};
use crate::text::text_run::bidi::BidiParagraph;
use crate::text::{FontId, FontOrigin, OwnedTextRun, TextRunContext};
use std::ops::Range;
use std::sync::Arc;

mod breaking;
mod cells;
mod detection;
mod toc;

pub(super) use cells::layout_cell;
pub(super) use toc::layout_title as layout_toc_title;

/// Paragraph resolution and shaping need only the actual faces and link
/// identities. Keeping this separate lets measured cells reuse the same
/// retained-glyph path without constructing a second document layout context.
#[derive(Clone, Copy)]
struct ShapingCx<'a> {
    faces: &'a Faces,
    link_targets: &'a [LinkTarget],
}

pub(super) fn needed(text: &str) -> bool {
    text.chars().any(|ch| {
        // The shaping profile also needs Arabic digits/marks, whose bidi
        // classes are not strong RTL. Other directional scripts must reach
        // a precise refusal instead of legacy left-to-right glyph fallback.
        matches!(ch,
            '\u{0590}'..='\u{08ff}'
            | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}'
        ) || detection::is_rtl(ch)
    })
}

fn failure(reason: impl std::fmt::Display) -> String {
    format!("PDF bidirectional text: {reason}")
}

pub(super) fn check(faces: &Faces) -> Result<()> {
    match faces.bidi_failure.borrow_mut().take() {
        Some(reason) => Err(RenderError::InvalidInput(reason)),
        None => Ok(()),
    }
}

pub(super) fn validate_unretained(text: &str) -> Result<()> {
    if needed(text) {
        Err(RenderError::InvalidInput(failure(
            "this text container has no paragraph-aware layout; use a prose paragraph, heading, list item, table cell, table of contents or running text",
        )))
    } else {
        Ok(())
    }
}

pub(super) fn validate_svg(svg: &PdfSvgImage) -> Result<()> {
    for element in &svg.elements {
        match element {
            SvgElement::Text(text) => validate_unretained(&text.text)?,
            SvgElement::Image(image) => {
                if let Some(svg) = &image.image.vector {
                    validate_svg(svg)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn validate_lines(lines: &[Line], faces: &Faces) -> Result<()> {
    for line in lines {
        if let Some(svg) = line
            .image
            .as_ref()
            .and_then(|image| image.image.vector.as_ref())
        {
            validate_svg(svg)?;
        }
        for segment in &line.segs {
            if segment.slot == F_IMAGE {
                if let Some(image) = inline_image::parts(&segment.text)
                    .and_then(|parts| inline_image::image_for(faces, parts.dest))
                    && let Some(svg) = &image.vector
                {
                    validate_svg(svg)?;
                }
            } else if !is_inline_object(segment.slot) && segment.positioned.is_none() {
                validate_unretained(&segment.text)?;
            }
        }
    }
    Ok(())
}

fn remember(faces: &Faces, reason: String) {
    let mut error = faces.bidi_failure.borrow_mut();
    if error.is_none() {
        *error = Some(reason);
    }
}

/// The preliminary breaker measures complete words through the same strict
/// shaper. Final paragraph-aware shaping is authoritative and transactional.
pub(super) fn measure(
    face: &Face,
    source: &str,
) -> std::result::Result<text_positioning::Run, String> {
    let paragraph = BidiParagraph::with_auto_direction(source).map_err(failure)?;
    let line = paragraph
        .shape_line(
            &face.font,
            0..source.len(),
            FontId::new(1),
            FontOrigin::BundledFace,
            f32::from(face.font.units_per_em),
        )
        .map_err(failure)?;
    let mut result = text_positioning::Run {
        glyphs: Vec::new(),
        unicode: Vec::new(),
        denominator: i64::from(face.font.units_per_em) * 1000,
    };
    for part in line.visual_runs() {
        let run = retained(
            face,
            &part.run,
            0..part.run.glyphs.len(),
            &part.run.logical_text,
        )?;
        result
            .glyphs
            .extend(run.glyphs.into_iter().map(|mut glyph| {
                glyph.source_start += part.span.byte_range.start;
                glyph.source_end += part.span.byte_range.start;
                glyph
            }));
        result.unicode.extend(run.unicode);
    }
    Ok(result)
}

/// Shape a complete unwrapped source such as resolved running text. A caller
/// that truncates the source keeps the original paragraph base while shaping
/// the final prefix afresh, so joining and neutral/digit order remain sound.
/// Initial shaping and speculative prefixes share the caller's work budget.
pub(super) fn single_line(
    text: &str,
    slot: u8,
    size: f32,
    faces: &Faces,
    direction: Option<Direction>,
    budget: &mut ShapeBudget,
) -> std::result::Result<(Vec<Seg>, f32), String> {
    if !size.is_finite() || size <= 0.0 {
        return Err(failure(
            "an unwrapped line needs a finite positive font size",
        ));
    }
    // One non-glue token preserves the resolved title's exact spaces. It is
    // still subject to the same source admission and retained glyph contract.
    let source = Source::new(&[Tok {
        text: text.to_owned(),
        slot,
        space: false,
        hard_break: false,
        literal: false,
        list_label: false,
        note_spans: note_tags::Spans::default(),
        link: None,
        strike: false,
    }])?;
    let paragraph = match direction {
        Some(direction) => BidiParagraph::new(&source.text, direction),
        None => BidiParagraph::with_auto_direction(&source.text),
    }
    .map_err(failure)?;
    let mut clusters = shape_line(
        &source,
        &paragraph,
        0..source.text.len(),
        size,
        ShapingCx {
            faces,
            link_targets: &[],
        },
        budget,
    )?;
    let mut advance = 0.0;
    for (_, segment) in &mut clusters {
        segment.x = advance;
        advance += segment.width;
    }
    clusters.sort_by_key(|(at, _)| *at);
    Ok((
        clusters.into_iter().map(|(_, segment)| segment).collect(),
        advance,
    ))
}

fn retained(
    face: &Face,
    shaped: &OwnedTextRun,
    glyphs: Range<usize>,
    text: &str,
) -> std::result::Result<text_positioning::Run, String> {
    let mut result = text_positioning::Run {
        glyphs: Vec::with_capacity(glyphs.len()),
        unicode: Vec::new(),
        denominator: i64::from(face.font.units_per_em) * 1000,
    };
    let local_start = shaped
        .glyphs
        .get(glyphs.start)
        .and_then(|glyph| shaped.clusters.get(glyph.cluster_index))
        .map_or(0, |cluster| cluster.byte_range.start);
    let whole = glyphs.start == 0 && glyphs.end == shaped.glyphs.len();
    for index in glyphs.clone() {
        let glyph = &shaped.glyphs[index];
        let cluster = &shaped.clusters[glyph.cluster_index];
        let source = &shaped.logical_text[cluster.byte_range.clone()];
        let bbox = face.font.glyph_bbox(glyph.glyph_id).unwrap_or([0; 4]);
        if glyph.y_advance != 0.0
            || glyph.x_advance > 1_000_000.0
            || glyph.x_offset.abs() > 1_000_000.0
            || glyph.y_offset.abs() > 1_000_000.0
        {
            return Err(failure(
                "glyph positioning exceeds the horizontal metric bounds",
            ));
        }
        result.glyphs.push(text_positioning::Glyph {
            id: glyph.glyph_id,
            advance: (glyph.x_advance as i64) * 1000,
            offset_x: (glyph.x_offset as i64) * 1000,
            offset_y: (glyph.y_offset as i64) * 1000,
            above: (i64::from(bbox[3]) + glyph.y_offset as i64).max(0) * 1000,
            below: (-i64::from(bbox[1]) - glyph.y_offset as i64).max(0) * 1000,
            cluster_end: index + 1 == glyphs.end
                || shaped.glyphs[index + 1].cluster_index != glyph.cluster_index,
            word_space: source.contains(' '),
            source_start: if whole {
                cluster.byte_range.start
            } else {
                cluster.byte_range.start - local_start
            },
            source_end: if whole {
                cluster.byte_range.end
            } else {
                cluster.byte_range.end - local_start
            },
        });
        if !source
            .chars()
            .any(|ch| face.font.glyph_index(ch) == glyph.glyph_id)
        {
            result.unicode.push((glyph.glyph_id, source.to_owned()));
        }
    }
    if !whole
        && result
            .glyphs
            .iter()
            .any(|glyph| glyph.source_end > text.len())
    {
        return Err(failure("shaped cluster escapes its retained source"));
    }
    Ok(result)
}

struct SourceSpan {
    range: Range<usize>,
    token: Tok,
}

struct Source {
    text: String,
    spans: Vec<SourceSpan>,
    hard_breaks: std::collections::BTreeSet<usize>,
}

impl Source {
    fn new(tokens: &[Tok]) -> std::result::Result<Self, String> {
        let mut text = String::new();
        let mut spans = Vec::new();
        let mut hard_breaks = std::collections::BTreeSet::new();
        for token in tokens {
            if is_inline_object(token.slot) || discretionary::hint(token).is_some() {
                return Err(failure(
                    "inline objects and discretionary controls are not admitted in bidirectional text",
                ));
            }
            let part = if token.space { " " } else { &token.text };
            if token.hard_break {
                hard_breaks.insert(text.trim_end_matches(' ').len());
            }
            if part.is_empty() || (token.space && (text.is_empty() || text.ends_with(' '))) {
                continue;
            }
            let start = text.len();
            text.push_str(part);
            spans.push(SourceSpan {
                range: start..text.len(),
                token: token.clone(),
            });
        }
        Ok(Self {
            text,
            spans,
            hard_breaks,
        })
    }

    fn owner(&self, at: usize) -> Option<&SourceSpan> {
        self.spans
            .get(self.spans.partition_point(|span| span.range.end <= at))
            .filter(|span| span.range.start <= at)
    }

    fn segment(&self, range: Range<usize>) -> std::result::Result<Seg, String> {
        let first = self
            .owner(range.start)
            .ok_or_else(|| failure("missing cluster style"))?;
        let token = &first.token;
        let mut notes = note_tags::Spans::default();
        let mut cursor = range.start;
        while cursor < range.end {
            let span = self
                .owner(cursor)
                .ok_or_else(|| failure("missing cluster source"))?;
            if span.token.slot != token.slot
                || span.token.link != token.link
                || span.token.strike != token.strike
                || span.token.list_label != token.list_label
            {
                return Err(failure(
                    "a shaping cluster crosses an inline style or link boundary; keep that cluster in one span",
                ));
            }
            let end = span.range.end.min(range.end);
            notes.append(
                &span
                    .token
                    .note_spans
                    .slice(cursor - span.range.start, end - span.range.start),
                cursor - range.start,
            );
            cursor = end;
        }
        let text = self.text[range].to_owned();
        Ok(Seg {
            x: 0.0,
            slot: token.slot,
            text_hash: seg_text_hash(&text),
            text,
            link: None,
            fill: if token.link.is_some() {
                Fill::Link
            } else {
                Fill::Black
            },
            strike: token.strike,
            task: None,
            list_label: token.list_label,
            note_spans: notes,
            width: 0.0,
            expansion_permille: 0,
            positioned: None,
        })
    }
}

/// Returns true after either completing directional layout or recording a
/// precise refusal. The caller must not publish a legacy glyph fallback.
pub(super) fn layout(
    tokens: &[Tok],
    indent: f32,
    size: f32,
    gap_after: f32,
    flow: FlowSpec,
    out: &mut Vec<Line>,
    cx: &mut LayoutCx<'_>,
) -> bool {
    if !tokens.iter().any(|token| needed(&token.text)) {
        return false;
    }
    match layout_inner(tokens, indent, size, gap_after, flow, cx) {
        Ok(lines) => out.extend(lines),
        Err(reason) => remember(cx.faces, reason),
    }
    true
}

fn layout_inner(
    tokens: &[Tok],
    indent: f32,
    size: f32,
    gap_after: f32,
    flow: FlowSpec,
    cx: &mut LayoutCx<'_>,
) -> std::result::Result<Vec<Line>, String> {
    let source = Source::new(tokens)?;
    let paragraph = BidiParagraph::with_auto_direction(&source.text).map_err(failure)?;
    let width = inline_paragraph_measure(tokens, cx.page, indent);
    let left = cx.page.left + indent;
    let mut policy = ParagraphPolicy::for_flow_in(flow.kind, cx.opts);
    // Dictionary and synthetic visible hyphens are LTR-only. Paragraph-wide
    // resolution addresses the original source that will actually be painted.
    policy.hyphenate = false;
    policy.microtype = crate::layout::MicrotypeOptions::DISABLED;
    policy.gradual_demerits = policy.justify && cx.opts.gradual_demerits;
    policy.river_penalty = cx.opts.river_penalty;
    policy.pareto_line_breaking = cx.opts.pareto_line_breaking;
    let mut result = breaking::layout(
        &source, &paragraph, left, width, size, gap_after, policy, cx,
    )?;
    mark_flow(&mut result, 0, flow.group, flow.kind);
    spacing::apply(&mut result, cx.opts);
    text_positioning::stamp_lines(&mut result, cx.faces);
    Ok(result)
}

fn shape_line(
    source: &Source,
    paragraph: &BidiParagraph<'_>,
    range: Range<usize>,
    size: f32,
    cx: ShapingCx<'_>,
    budget: &mut ShapeBudget,
) -> std::result::Result<Vec<(usize, Seg)>, String> {
    let mut result = Vec::new();
    for (span, script) in paragraph.shaping_spans(range).map_err(failure)? {
        let direction = span.direction();
        let mut pieces = Vec::new();
        let mut start = span.byte_range.start;
        while start < span.byte_range.end {
            let first = source
                .owner(start)
                .ok_or_else(|| failure("missing font span"))?;
            let slot = first.token.slot;
            let mut end = first.range.end.min(span.byte_range.end);
            while end < span.byte_range.end {
                let next = source
                    .owner(end)
                    .ok_or_else(|| failure("missing font span"))?;
                if next.token.slot != slot {
                    break;
                }
                end = next.range.end.min(span.byte_range.end);
            }
            if end < span.byte_range.end
                && script == *b"arab"
                && source.text[..end]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch != ' ')
                && source.text[end..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch != ' ')
            {
                return Err(failure(
                    "Arabic joining across a font change is not supported; keep the word in one face",
                ));
            }
            pieces.push((start..end, slot));
            start = end;
        }
        if direction == Direction::RightToLeft {
            pieces.reverse();
        }
        for (range, slot) in pieces {
            let face = cx.faces.face(slot);
            let fragment = &source.text[range.clone()];
            let options = ShapeOptions {
                direction,
                script,
                ..ShapeOptions::default()
            };
            let shaped = face
                .font
                .shape_budgeted(fragment, &options, budget)
                .map_err(failure)?;
            let owned = OwnedTextRun::from_shaped_run(
                TextRunContext {
                    font_id: FontId::new(u64::from(slot)),
                    font_size: f32::from(face.font.units_per_em),
                    script,
                    language: options.language,
                    direction,
                    font_origin: FontOrigin::BundledFace,
                },
                &shaped,
                1.0,
            )
            .map_err(failure)?;
            let mut clusters: Vec<_> = owned.clusters.iter().collect();
            clusters.sort_by_key(|cluster| cluster.glyph_range.start);
            for cluster in clusters {
                let start = range.start + cluster.byte_range.start;
                let end = range.start + cluster.byte_range.end;
                let mut segment = source.segment(start..end)?;
                segment.link = resolve_seg_link(
                    cx.link_targets,
                    source.owner(start).and_then(|span| span.token.link),
                );
                let run = retained(face, &owned, cluster.glyph_range.clone(), &segment.text)?;
                segment.width = run.width(font_size_of(size)).to_points_f32();
                segment.positioned = Some(Arc::new(run));
                result.push((start, segment));
            }
        }
    }
    Ok(result)
}
