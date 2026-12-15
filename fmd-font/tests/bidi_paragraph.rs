//! Resolve once before wrapping; compare actual line plans with FriBidi.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fmd_font::CaretAffinity::{Leading, Trailing};
use fmd_font::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
use fmd_font::shaping::{ShapeBudget, ShapeErrorKind};
use fmd_font::text_run::bidi::{
    BidiLine, BidiParagraph, LineError, MAX_LINE_SCALARS, MAX_PARAGRAPH_RUNS,
    MAX_PARAGRAPH_SCALARS, directional_spans,
};
use fmd_font::{Font, FontId, FontOrigin};

const FACE: &[u8] = include_bytes!("../fonts/test-bidi/FmdBidi.ttf");

#[test]
fn wrapped_lines_match_independent_paragraph_and_line_resolution() {
    let mut count = 0;
    for row in include_str!("../fonts/test-bidi/paragraph-reference.tsv")
        .lines()
        .filter(|row| !row.starts_with('#'))
    {
        let f: Vec<_> = row.split('\t').collect();
        let text = f[1];
        let direction = if f[0] == "ltr" { Ltr } else { Rtl };
        let p = BidiParagraph::new(text, direction).unwrap();
        let mut offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).collect();
        offsets.push(text.len());
        let start: usize = f[2].parse().unwrap();
        let end: usize = f[3].parse().unwrap();
        let mut levels = vec![b'?'; offsets.len() - 1];
        for span in p.logical_spans() {
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
        }
        assert_eq!(levels, f[4].as_bytes(), "paragraph {row}");
        let spans = p.visual_spans(offsets[start]..offsets[end]).unwrap();
        let mut order = Vec::new();
        for span in spans {
            assert_eq!(
                &text[span.byte_range.clone()],
                &text[offsets[span.utf16_range.start]..offsets[span.utf16_range.end]]
            );
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
            let mut indices: Vec<_> = span.utf16_range.collect();
            if span.level % 2 == 1 {
                indices.reverse();
            }
            order.extend(indices);
        }
        assert_eq!(&levels[start..end], f[5].as_bytes(), "line {row}");
        let expected: Vec<usize> = f[6].split(',').map(|s| s.parse().unwrap()).collect();
        assert_eq!(order, expected, "order {row}");
        count += 1;
    }
    assert_eq!(count, 560);
}

#[test]
fn preceding_arabic_context_and_cross_line_brackets_survive_wraps() {
    let source = "a ب 12,34 b";
    let start = source.find('1').unwrap();
    let p = BidiParagraph::new(source, Ltr).unwrap();
    let spans = p.visual_spans(start..source.len()).unwrap();
    assert_eq!(spans[0].level, 2);
    // A fresh paragraph would wrongly resolve these European numbers to L.
    assert_eq!(
        directional_spans(&source[start..], Ltr).unwrap()[0].level,
        0
    );
    let source = "a (a 12) ب";
    let start = source.find('(').unwrap();
    let p = BidiParagraph::new(source, Rtl).unwrap();
    assert_ne!(
        p.visual_spans(start..start + 1).unwrap()[0].level,
        directional_spans("(", Rtl).unwrap()[0].level
    );
}

#[test]
fn trailing_whitespace_resets_without_losing_the_next_lines_context() {
    let source = "ب a   b ب";
    let end = source.find('b').unwrap();
    let p = BidiParagraph::new(source, Rtl).unwrap();
    assert!(
        p.logical_spans()
            .iter()
            .any(|s| s.level == 2 && s.byte_range.contains(&(end - 1)))
    );
    let first = p.visual_spans(0..end).unwrap();
    assert_eq!(first[0].byte_range, end - 3..end);
    assert_eq!(first[0].level, 1);
    let second = p.visual_spans(end..source.len()).unwrap();
    assert_eq!(second.last().unwrap().level, 2);
    assert_eq!(first, p.visual_spans(0..end).unwrap());
}

#[test]
fn shaped_line_interaction_uses_original_paragraph_offsets() {
    let font = Font::parse_static(FACE).unwrap();
    let text = "a بَب ١٢.٣ fi";
    let p = BidiParagraph::new(text, Rtl).unwrap();
    for range in [0..2, 2..text.len(), 2..2, text.len()..text.len()] {
        let line = p
            .shape_line(
                &font,
                range.clone(),
                FontId(5),
                FontOrigin::BundledFace,
                10.0,
            )
            .unwrap();
        assert_eq!(line.byte_range(), range);
        assert_eq!(
            line.utf16_range(),
            text[..range.start].encode_utf16().count()..text[..range.end].encode_utf16().count()
        );
        assert!(line.caret_at_byte(range.start, Leading).is_some());
        assert!(line.caret_at_byte(range.end, Trailing).is_some());
        if range.start != 0 {
            assert!(line.caret_at_byte(0, Leading).is_none());
        }
        for part in line.visual_runs() {
            assert_eq!(part.run.logical_text, text[part.span.byte_range.clone()]);
            for cluster in &part.run.clusters {
                let hit = line.hit_test(part.origin_x + cluster.x_start + cluster.advance() * 0.25);
                assert!(
                    range.contains(&hit.caret.byte_offset) || hit.caret.byte_offset == range.end
                );
                assert_eq!(
                    line.caret_at_byte(hit.caret.byte_offset, hit.caret.affinity),
                    Some(hit.caret)
                );
                assert_eq!(
                    line.caret_at_utf16(hit.caret.utf16_offset, hit.caret.affinity),
                    Some(hit.caret)
                );
            }
        }
        if range.is_empty() {
            assert_eq!(line.hit_test(0.0).caret.byte_offset, range.start);
            assert!(line.selection_rects(range, 0.0, 10.0).is_empty());
        } else {
            let rects = line.selection_rects(range, 0.0, 10.0);
            assert_eq!(rects.len(), 1);
            assert_eq!(rects[0].width, line.total_advance());
        }
    }
}

#[test]
fn whole_line_compatibility_and_explicit_base_detection() {
    let font = Font::parse_static(FACE).unwrap();
    for text in ["", "a(بَب ١٢.٣)fi", "ب 12 a", "a\u{301}بَبfi "] {
        for direction in [Ltr, Rtl] {
            let p = BidiParagraph::new(text, direction).unwrap();
            assert_eq!(
                p.shape_line(
                    &font,
                    0..text.len(),
                    FontId(5),
                    FontOrigin::BundledFace,
                    10.0
                )
                .unwrap(),
                BidiLine::shape(
                    &font,
                    text,
                    direction,
                    FontId(5),
                    FontOrigin::BundledFace,
                    10.0
                )
                .unwrap()
            );
        }
    }
    for (text, expected) in [("12 ب a", Rtl), ("١٢ a ب", Ltr), ("١٢", Ltr), ("", Ltr)] {
        assert_eq!(
            BidiParagraph::with_auto_direction(text)
                .unwrap()
                .base_direction(),
            expected
        );
    }
}

#[test]
fn paragraph_line_range_and_shared_work_limits_are_independent() {
    let source = "a".repeat(MAX_PARAGRAPH_SCALARS);
    let p = BidiParagraph::new(&source, Ltr).unwrap();
    assert!(p.visual_spans(0..MAX_LINE_SCALARS).is_ok());
    assert_eq!(
        p.visual_spans(0..MAX_LINE_SCALARS + 1),
        Err(LineError::BudgetExceeded)
    );
    assert!(matches!(
        BidiParagraph::new(&format!("{source}a"), Ltr),
        Err(LineError::BudgetExceeded)
    ));
    assert!(matches!(
        BidiParagraph::new(&"aب".repeat(MAX_PARAGRAPH_RUNS), Ltr),
        Err(LineError::BudgetExceeded)
    ));
    let p = BidiParagraph::new("a ب", Rtl).unwrap();
    for range in [0..10, std::ops::Range { start: 3, end: 2 }, 0..3, 3..4] {
        assert_eq!(p.visual_spans(range), Err(LineError::InvalidRange));
    }
    for text in ["a\nب", "a\tب", "a\u{2067}ب", "aא"] {
        assert!(matches!(
            BidiParagraph::new(text, Ltr),
            Err(LineError::Unsupported { byte: 1, .. })
        ));
    }
    let font = Font::parse_static(FACE).unwrap();
    let text = "بَب بب";
    let p = BidiParagraph::new(text, Rtl).unwrap();
    let mut budget = ShapeBudget::with_limits(0, 0);
    for range in [0..6, 7..text.len()] {
        assert!(
            matches!(p.shape_line_budgeted(&font, range, FontId(1), FontOrigin::BundledFace, 10.0, &mut budget),
            Err(LineError::Shape(e)) if e.kind == ShapeErrorKind::BudgetExceeded)
        );
    }
    // A fresh explicit transaction still works after the failed one.
    assert!(
        p.shape_line(
            &font,
            0..text.len(),
            FontId(1),
            FontOrigin::BundledFace,
            10.0
        )
        .is_ok()
    );
}

#[test]
fn wrapping_preserves_paragraph_script_context_for_common_numerals() {
    // Both lookbehind and leading lookahead must survive a physical wrap.
    // Unicode level 2 alone cannot distinguish Latin from Arabic numerals.
    for (text, range) in [("١2,34", 2..6), ("1١", 0..1), ("١2a34", 2..3)] {
        let p = BidiParagraph::new(text, Rtl).unwrap();
        let clipped = p.shaping_spans(range.clone()).unwrap();
        assert_eq!(clipped.len(), 1);
        assert_eq!(clipped[0].0.byte_range, range);
        assert_eq!(clipped[0].1, *b"arab");
    }
    let p = BidiParagraph::new("١2 a34", Rtl).unwrap();
    assert_eq!(p.shaping_spans(5..7).unwrap()[0].1, *b"latn");
    // Resetting trailing whitespace still establishes the line's base level.
    let p = BidiParagraph::new("a   b", Rtl).unwrap();
    let spans = p.shaping_spans(0..4).unwrap();
    assert_eq!((spans[0].0.level, spans[0].1), (1, *b"arab"));
    assert_eq!((spans[1].0.level, spans[1].1), (2, *b"latn"));
}
