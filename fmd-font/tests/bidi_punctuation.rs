//! Native consumer regressions with independent FriBidi/HarfBuzz expectations.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fmd_font::CaretAffinity::{Leading, Trailing};
use fmd_font::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
use fmd_font::raster::{Grayscale, RasterOptions};
use fmd_font::shaping::{ShapeErrorKind, ShapeOptions};
use fmd_font::text_run::bidi::{BidiLine, LineError, MAX_LINE_RUNS, directional_spans};
use fmd_font::{Direction, Font, FontId, FontOrigin};

const FACE: &[u8] = include_bytes!("../fonts/test-bidi/FmdBidi.ttf");

fn shape(font: &Font, text: &str, base: Direction) -> Result<BidiLine, LineError> {
    BidiLine::shape(font, text, base, FontId(19), FontOrigin::BundledFace, 10.0)
}

fn levels(text: &str, base: Direction) -> Vec<u8> {
    let mut result = vec![0; text.encode_utf16().count()];
    for span in directional_spans(text, base).unwrap() {
        assert_eq!(
            text[span.byte_range].encode_utf16().count(),
            span.utf16_range.len()
        );
        result[span.utf16_range].fill(b'0' + span.level);
    }
    result
}

#[test]
fn bracket_levels_and_visual_source_order_match_fribidi() {
    let font = Font::parse_static(FACE).unwrap();
    let mut count = 0;
    for row in include_str!("../fonts/test-bidi/fribidi-reference.tsv")
        .lines()
        .filter(|row| !row.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let base = if fields[0] == "ltr" { Ltr } else { Rtl };
        let text = fields[1];
        assert_eq!(levels(text, base), fields[2].as_bytes(), "{row}");
        let byte_offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).collect();
        let expected: Vec<_> = fields[3]
            .split(',')
            .map(|index| byte_offsets[index.parse::<usize>().unwrap()])
            .collect();
        let line = shape(&font, text, base).unwrap();
        let actual: Vec<_> = line
            .visual_runs()
            .iter()
            .flat_map(|part| {
                assert_eq!(&text[part.span.byte_range.clone()], part.run.logical_text);
                part.run.glyphs.iter().map(move |glyph| {
                    part.span.byte_range.start
                        + part.run.clusters[glyph.cluster_index].byte_range.start
                })
            })
            .collect();
        // The corpus has no combining marks or ligature input, so every
        // scalar has one cluster even when Arabic joining changes its glyph.
        assert_eq!(actual, expected, "{row}");
        count += 1;
    }
    assert_eq!(count, 78);
}

#[test]
fn mirrored_glyphs_and_ltr_arabic_number_positions_match_harfbuzz() {
    let font = Font::parse_static(FACE).unwrap();
    let mut count = 0;
    for row in include_str!("../fonts/test-bidi/harfbuzz-reference.tsv")
        .lines()
        .filter(|row| !row.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let options = ShapeOptions {
            script: fields[0].as_bytes().try_into().unwrap(),
            direction: if fields[1] == "ltr" { Ltr } else { Rtl },
            ..Default::default()
        };
        let run = font.shape(fields[2], &options).unwrap();
        assert_eq!(run.logical_text(), fields[2]);
        let expected: Vec<Vec<i32>> = fields[3]
            .split(';')
            .map(|glyph| glyph.split(',').map(|v| v.parse().unwrap()).collect())
            .collect();
        let actual: Vec<Vec<i32>> = run
            .glyphs
            .iter()
            .map(|g| {
                vec![
                    i32::from(g.glyph_id),
                    g.cluster.start as i32,
                    g.cluster.end as i32,
                    g.x_advance,
                    g.y_advance,
                    g.x_offset,
                    g.y_offset,
                ]
            })
            .collect();
        assert_eq!(actual, expected, "{row}");
        count += 1;
    }
    assert_eq!(count, 16);
}

#[test]
fn mirrored_ink_numbers_and_marks_keep_original_interaction_coordinates() {
    let font = Font::parse_static(FACE).unwrap();
    let text = "a(بَب ١٢.٣)fi";
    for base in [Ltr, Rtl] {
        let line = shape(&font, text, base).unwrap();
        for part in line.visual_runs() {
            for cluster in &part.run.clusters {
                let x = part.origin_x + cluster.x_start + cluster.advance() * 0.25;
                let hit = line.hit_test(x);
                let caret = hit.caret;
                assert_eq!(
                    line.caret_at_byte(caret.byte_offset, caret.affinity),
                    Some(caret)
                );
                assert_eq!(
                    line.caret_at_utf16(caret.utf16_offset, caret.affinity),
                    Some(caret)
                );
                assert_eq!(
                    caret.utf16_offset,
                    text[..caret.byte_offset].encode_utf16().count()
                );
                assert_eq!(
                    hit.cluster_index,
                    part.first_cluster + cluster.cluster_index
                );
            }
        }
        let selection = line.selection_rects(0..text.len(), 4.0, 12.0);
        assert_eq!(selection.len(), 1);
        assert_eq!(
            (selection[0].x, selection[0].width),
            (0.0, line.total_advance())
        );
        assert!(line.caret_at_byte(3, Leading).is_none());
        let number = text.find('١').unwrap();
        assert!(line.caret_at_byte(number + 1, Trailing).is_none());
        assert_eq!(
            line.visual_runs()
                .iter()
                .find(|p| p.run.logical_text.contains('١'))
                .unwrap()
                .run
                .context
                .script,
            *b"arab"
        );
    }
    // A level-2 run can contain both scripts. Keep Arabic digits in numerical
    // order and apply their actual Arabic GPOS pair rather than Latin metrics.
    let mixed = shape(&font, "a١٢b", Rtl).unwrap();
    assert_eq!(
        mixed
            .visual_runs()
            .iter()
            .map(|p| p.run.context.script)
            .collect::<Vec<_>>(),
        [*b"latn", *b"arab", *b"latn"]
    );
    let numbers = &mixed.visual_runs()[1].run;
    assert_eq!(numbers.context.direction, Ltr);
    assert_eq!(numbers.glyphs[0].glyph_id, font.glyph_index('١'));
    assert_eq!(numbers.glyphs[1].glyph_id, font.glyph_index('٢'));
    assert!(
        (numbers.glyphs[0].x_advance
            - (f32::from(font.advance_width(font.glyph_index('١'))) - 35.0) * 0.01)
            .abs()
            < 0.00001
    );
    let raster = |line: &BidiLine| {
        line.rasterize(
            RasterOptions::default(),
            |_| Some(&font),
            &mut Grayscale::default(),
        )
        .unwrap()
    };
    // Actual coverage and measured advance use the counterpart glyph. The
    // original opener remains the source text despite its right-facing ink.
    let mirrored = shape(&font, "(", Rtl).unwrap();
    assert_eq!(mirrored.visual_runs()[0].run.logical_text, "(");
    let ink = raster(&mirrored);
    assert_eq!(ink, raster(&shape(&font, ")", Ltr).unwrap()));
    assert_ne!(ink, raster(&shape(&font, "(", Ltr).unwrap()));
    assert!(ink[0].coverage.iter().any(|&alpha| alpha != 0));
}

#[test]
fn bracket_depth_script_budget_and_unsupported_text_keep_explicit_boundaries() {
    // Unicode 17 BD16 discards the entire pair list at depth 64. FriBidi
    // 1.0.16 retains preceding pairs here, so this boundary follows the
    // normative algorithm rather than storing that older oracle behavior.
    for depth in [63, 64] {
        let text = format!("a(ب) {}ب{}", "(".repeat(depth), ")".repeat(depth));
        let observed = levels(&text, Ltr);
        let mut expected = if depth == 63 {
            b"00100".to_vec()
        } else {
            b"00111".to_vec()
        };
        expected.extend(std::iter::repeat_n(
            if depth == 63 { b'0' } else { b'1' },
            depth,
        ));
        expected.push(b'1');
        expected.extend(std::iter::repeat_n(b'0', depth));
        assert_eq!(observed, expected);
    }
    let font = Font::parse_static(FACE).unwrap();
    assert_eq!(
        shape(&font, &"a١".repeat(MAX_LINE_RUNS / 2 + 1), Rtl),
        Err(LineError::BudgetExceeded)
    );
    for (text, byte, scalar) in [
        ("(א)", 1, 'א'),
        ("(\u{2067})", 1, '\u{2067}'),
        ("(\u{301})", 1, '\u{301}'),
    ] {
        assert_eq!(
            shape(&font, text, Rtl),
            Err(LineError::Unsupported { byte, scalar })
        );
    }
    let options = ShapeOptions {
        script: *b"arab",
        direction: Ltr,
        ..Default::default()
    };
    for text in ["ب", "١ب", "١\u{64e}", "a"] {
        assert_eq!(
            font.shape(text, &options).unwrap_err().kind,
            ShapeErrorKind::UnsupportedScript
        );
    }
}
