//! UCR-12b G3 mixed line consumer. Run cargo test -p fmd-font --test bidi_line.
//! G4 scripts and explicit formatting controls are separate admission work.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fmd_font::CaretAffinity::{Leading, Trailing};
use fmd_font::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
use fmd_font::shaping::ShapeErrorKind;
use fmd_font::text_run::bidi::{
    BidiLine, LineError, MAX_LINE_RUNS, MAX_LINE_SCALARS, directional_spans,
};
use fmd_font::{Direction, Font, FontId, FontOrigin};

const FACE: &[u8] = include_bytes!("../fonts/test-shaping/FmdShaping.ttf");

fn shape(text: &str, base: Direction, size: f32) -> Result<BidiLine, LineError> {
    BidiLine::shape(
        &Font::parse(FACE.to_vec()).unwrap(),
        text,
        base,
        FontId::new(7),
        FontOrigin::BundledFace,
        size,
    )
}

#[test]
fn resolved_levels_match_independent_fribidi_vectors() {
    // fribidi_log2vis, explicit paragraph base LTR then RTL. Levels are in
    // original scalar order. Spaces at either edge are intentional.
    for (text, ltr, rtl) in [
        ("aبَبb", "01110", "21112"),
        ("بَabب", "11001", "11221"),
        ("a بَب b", "0011100", "2111112"),
        ("a بَب ", "001110", "211111"),
        ("ب ab ب", "100001", "112211"),
        ("a1.2ب12.34!", "00001222220", "22221222221"),
        ("ب12 a", "12200", "12212"),
        ("aب12بb", "012210", "212212"),
        ("ب $12% ab ", "1112200000", "1112211221"),
        ("aa!ب?bb", "0001000", "2211122"),
        (" a\u{301}بَبfi ", "000111000", "122111221"),
    ] {
        for (base, expected) in [(Ltr, ltr), (Rtl, rtl)] {
            let mut observed = vec![0; text.encode_utf16().count()];
            for span in directional_spans(text, base).unwrap() {
                let fragment = &text[span.byte_range.clone()];
                assert_eq!(fragment.encode_utf16().count(), span.utf16_range.len());
                observed[span.utf16_range].fill(b'0' + span.level);
            }
            assert_eq!(observed, expected.as_bytes(), "{text:?} {base:?}");
        }
    }
    let text = "ب12 a";
    for (base, expected) in [
        (Ltr, ["12", "ب", " a"].as_slice()),
        (Rtl, ["a", " ", "12", "ب"].as_slice()),
    ] {
        let spans = directional_spans(text, base).unwrap();
        assert_eq!(
            spans
                .into_iter()
                .map(|span| &text[span.byte_range])
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn paint_order_matches_harfbuzz_runs_without_reversing_attached_marks() {
    // Glyph IDs, design advances and mark offsets from test-shaping/
    // harfbuzz-reference.tsv. The pen positions add the three visual runs.
    for (base, expected) in [(Ltr, [2, 7, 14, 21, 12, 6]), (Rtl, [6, 14, 21, 12, 2, 7])] {
        let line = shape("a\u{301}بَبfi", base, 10.0).unwrap();
        let runs = line.visual_runs();
        assert_eq!(runs.len(), 3);
        assert_eq!(
            runs.iter()
                .flat_map(|r| r.run.glyphs.iter().map(|g| g.glyph_id))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            runs.iter().map(|r| r.origin_x).collect::<Vec<_>>(),
            [0.0, 5.0, 15.0]
        );
        assert_eq!(line.total_advance(), 20.0);
        let middle = &runs[1];
        assert_eq!(middle.span.byte_range, 3..9);
        assert_eq!(middle.span.utf16_range, 2..5);
        assert_eq!(middle.first_cluster, 1);
        assert_eq!(middle.run.context.direction, Rtl);
        let mark = middle.run.glyphs[1];
        assert_eq!(
            (mark.x_advance, mark.x_offset, mark.y_offset),
            (0.0, 1.5, 5.0)
        );
    }
}

#[test]
fn affinity_and_cursor_motion_follow_the_actual_cluster_edges() {
    let line = shape("aبَبb", Ltr, 10.0).unwrap();
    assert_eq!(line.caret_at_byte(1, Leading).unwrap().visual_x, 15.0);
    assert_eq!(line.caret_at_byte(1, Trailing).unwrap().visual_x, 5.0);
    assert_eq!(line.caret_at_byte(3, Leading).unwrap().byte_offset, 1);
    assert_eq!(line.caret_at_byte(3, Trailing).unwrap().byte_offset, 5);
    assert!(line.caret_at_byte(2, Leading).is_none());
    for (direction, start, steps) in [
        (Ltr, 0, [(1, 5.0), (5, 10.0), (1, 15.0), (8, 20.0)]),
        (Rtl, 8, [(7, 15.0), (5, 10.0), (7, 5.0), (0, 0.0)]),
    ] {
        let mut pos = line.caret_at_byte(start, Leading).unwrap();
        for (byte, x) in steps {
            pos = line
                .move_visual(pos.byte_offset, pos.affinity, direction)
                .unwrap();
            assert_eq!((pos.byte_offset, pos.visual_x), (byte, x));
            assert_eq!(
                line.caret_at_utf16(pos.utf16_offset, pos.affinity),
                Some(pos)
            );
        }
        assert!(
            line.move_visual(pos.byte_offset, pos.affinity, direction)
                .is_none()
        );
    }
}

#[test]
fn partial_logical_ranges_cover_whole_clusters_in_disjoint_visual_regions() {
    let line = shape("aبَبb", Ltr, 10.0).unwrap();
    let rects = line.selection_rects(0..3, 12.0, 13.0);
    assert_eq!(rects.len(), 2);
    assert_eq!(
        rects.iter().map(|r| (r.x, r.width)).collect::<Vec<_>>(),
        [(0.0, 5.0), (10.0, 5.0)]
    );
    assert_eq!(rects, line.selection_rects(0..5, 12.0, 13.0));
    assert_eq!(line.selection_rects(0..8, 12.0, 13.0)[0].width, 20.0);
    for invalid in [0..4, 2..8, 0..9, 3..3] {
        assert!(line.selection_rects(invalid, 0.0, 10.0).is_empty());
    }
}

#[test]
fn all_visual_cluster_hits_round_trip_in_both_base_directions() {
    for text in [
        "aبَبb",
        "ببabلا",
        "a\u{301}بََبfi",
        "ب ab ب",
        "لاfiلا",
        "ab بب ab",
    ] {
        for base in [Ltr, Rtl] {
            for size in [10.0, 15.625, 32.0] {
                let line = shape(text, base, size).unwrap();
                for part in line.visual_runs() {
                    assert_eq!(&text[part.span.byte_range.clone()], part.run.logical_text);
                    for cluster in &part.run.clusters {
                        for frac in [0.25, 0.75] {
                            let hit = line.hit_test(
                                part.origin_x + cluster.x_start + frac * cluster.advance(),
                            );
                            let pos = hit.caret;
                            assert!(hit.is_exact);
                            assert_eq!(
                                hit.cluster_index,
                                part.first_cluster + cluster.cluster_index
                            );
                            assert_eq!(
                                line.caret_at_byte(pos.byte_offset, pos.affinity),
                                Some(pos)
                            );
                            assert_eq!(
                                line.caret_at_utf16(pos.utf16_offset, pos.affinity),
                                Some(pos)
                            );
                            assert_eq!(
                                pos.utf16_offset,
                                text[..pos.byte_offset].encode_utf16().count()
                            );
                        }
                    }
                }
                let all = line.selection_rects(0..text.len(), 0.0, size);
                assert_eq!(all.len(), 1);
                assert_eq!((all[0].x, all[0].width), (0.0, line.total_advance()));
            }
        }
    }
}

#[test]
fn unsupported_text_missing_glyphs_and_excess_work_fail_with_line_context() {
    for scalar in ['א', 'ह', '中', '\u{2067}', '\u{202b}', '\n', '('] {
        let text = format!("ب{scalar}a");
        assert_eq!(
            shape(&text, Ltr, 10.0),
            Err(LineError::Unsupported { byte: 2, scalar })
        );
    }
    assert!(
        matches!(shape("بaZ",Rtl,10.0),Err(LineError::Shape(e)) if e.kind==ShapeErrorKind::MissingGlyph && e.text_offset==Some(3))
    );
    assert_eq!(shape("a", Ltr, f32::NAN), Err(LineError::InvalidGeometry));
    assert_eq!(
        directional_spans(&"a".repeat(MAX_LINE_SCALARS + 1), Ltr),
        Err(LineError::BudgetExceeded)
    );
    assert_eq!(
        directional_spans(&"aب".repeat(MAX_LINE_RUNS / 2 + 1), Ltr),
        Err(LineError::BudgetExceeded)
    );
    let empty = shape("", Rtl, 10.0).unwrap();
    assert_eq!(
        empty.hit_test(0.0).caret,
        empty.caret_at_byte(0, Leading).unwrap()
    );
    assert!(empty.caret_at_byte(1, Leading).is_none());
}
