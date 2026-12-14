//! Real, unchanged Noto Kufi Arabic with default-feature HarfBuzz references.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_font::raster::{Grayscale, RasterOptions};
use fmd_font::shaping::{ShapeBudget, ShapeErrorKind, ShapeOptions, ShapedRun};
use fmd_font::text_run::bidi::directional_spans;
use fmd_font::{CaretAffinity, Direction, Font, FontId, FontOrigin, OwnedTextRun, TextRunContext};
use std::collections::BTreeMap;

const FACE: &[u8] = include_bytes!("../fonts/test-noto-kufi/NotoKufiArabic-Regular.ttf");
const REFERENCES: &str = include_str!("../fonts/test-noto-kufi/harfbuzz-reference.tsv");

struct Reference {
    name: &'static str,
    direction: Direction,
    text: &'static str,
    glyphs: Vec<[i32; 7]>,
}

fn references() -> impl Iterator<Item = Reference> {
    REFERENCES
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let columns: Vec<_> = line.split('\t').collect();
            assert_eq!(columns.len(), 5);
            assert_eq!(columns[1], "arab");
            let direction = match columns[2] {
                "ltr" => Direction::LeftToRight,
                "rtl" => Direction::RightToLeft,
                other => panic!("unexpected direction {other}"),
            };
            Reference {
                name: columns[0],
                direction,
                text: columns[3],
                glyphs: columns[4]
                    .split(';')
                    .map(|record| {
                        record
                            .split(',')
                            .map(|value| value.parse::<i32>().unwrap())
                            .collect::<Vec<_>>()
                            .try_into()
                            .unwrap()
                    })
                    .collect(),
            }
        })
}

fn shape(font: &Font, reference: &Reference) -> ShapedRun {
    font.shape(
        reference.text,
        &ShapeOptions {
            script: *b"arab",
            direction: reference.direction,
            ..ShapeOptions::default()
        },
    )
    .unwrap_or_else(|error| panic!("{}: {error}", reference.name))
}

#[test]
fn unchanged_production_face_matches_default_harfbuzz_for_every_saved_case() {
    let font = Font::parse_static(FACE).unwrap();
    assert_eq!(FACE.len(), 176_740);
    assert_eq!(font.units_per_em, 1000);
    assert_eq!(font.num_glyphs, 733);
    let mut count = 0;
    for reference in references() {
        let run = shape(&font, &reference);
        assert_eq!(run.logical_text(), reference.text, "{}", reference.name);
        assert_eq!(run.direction, reference.direction, "{}", reference.name);
        let actual: Vec<_> = run
            .glyphs
            .iter()
            .map(|glyph| {
                [
                    i32::from(glyph.glyph_id),
                    glyph.cluster.start as i32,
                    glyph.cluster.end as i32,
                    glyph.x_advance,
                    glyph.y_advance,
                    glyph.x_offset,
                    glyph.y_offset,
                ]
            })
            .collect();
        assert_eq!(actual, reference.glyphs, "{}", reference.name);
        count += 1;
    }
    assert_eq!(count, 45);
}

#[test]
fn real_ligature_and_filtered_mark_geometry_retains_atomic_source_interaction_and_ink() {
    let font = Font::parse_static(FACE).unwrap();
    let id = FontId::from_font_data(FACE);
    let size = 18.0;
    let scale = size / f32::from(font.units_per_em);
    let names = [
        "mark_before_joined_ligature",
        "mark_after_joined_ligature",
        "joined_ligature_both_components",
        "joined_ligature_stacked_first_component",
        "joined_ligature_stacked_last_component",
        "upper_lower_filtering",
    ];
    let mut count = 0;
    for reference in references().filter(|reference| names.contains(&reference.name)) {
        let shaped = shape(&font, &reference);
        let run = OwnedTextRun::from_shaped_run(
            TextRunContext {
                font_id: id,
                font_size: size,
                script: *b"arab",
                language: *b"dflt",
                direction: reference.direction,
                font_origin: FontOrigin::BundledFace,
            },
            &shaped,
            scale,
        )
        .unwrap();
        assert_eq!(run.logical_text, reference.text);
        // Geometry comes from the independent visual-order HarfBuzz advances,
        // rather than from the native run being checked.
        let mut geometry = BTreeMap::new();
        let mut pen = 0_i32;
        for glyph in &reference.glyphs {
            let interval = geometry
                .entry((glyph[1] as usize, glyph[2] as usize))
                .or_insert((pen, pen));
            pen += glyph[3];
            interval.1 = pen;
        }
        assert_eq!(run.clusters.len(), geometry.len());
        assert!((run.total_advance - pen as f32 * scale).abs() < 0.001);
        for (cluster, (&(start, end), &(left, right))) in run.clusters.iter().zip(&geometry) {
            assert_eq!(cluster.byte_range, start..end);
            assert_eq!(
                cluster.utf16_range,
                reference.text[..start].encode_utf16().count()
                    ..reference.text[..end].encode_utf16().count()
            );
            assert!((cluster.x_start - left as f32 * scale).abs() < 0.001);
            assert!((cluster.x_end - right as f32 * scale).abs() < 0.001);
            let quarter = (left as f32 + (right - left) as f32 * 0.25) * scale;
            let hit = run.hit_test(quarter);
            assert_eq!(
                run.caret_at_byte(hit.caret.byte_offset, hit.caret.affinity),
                Some(hit.caret)
            );
            assert_eq!(
                run.caret_at_utf16(hit.caret.utf16_offset, hit.caret.affinity),
                Some(hit.caret)
            );
            let first = reference.text[start..end].chars().next().unwrap();
            let selected = run.selection_rects(start..start + first.len_utf8(), 3.0, 24.0);
            assert_eq!(selected.len(), 1);
            assert!((selected[0].x - left as f32 * scale).abs() < 0.001);
            assert!((selected[0].width - (right - left) as f32 * scale).abs() < 0.001);
            for (relative, _) in reference.text[start..end].char_indices().skip(1) {
                let inside = start + relative;
                let leading = run.caret_at_byte(inside, CaretAffinity::Leading).unwrap();
                let trailing = run.caret_at_byte(inside, CaretAffinity::Trailing).unwrap();
                assert_eq!((leading.byte_offset, trailing.byte_offset), (start, end));
            }
        }
        // The unchanged production outlines reach the actual mask backend.
        // This asserts retained geometry and nonempty ink, not pixel parity.
        let masks = run
            .rasterize(
                RasterOptions::default(),
                |font_id| (font_id == id).then_some(&font),
                &mut Grayscale::default(),
            )
            .unwrap();
        assert_eq!(masks.len(), reference.glyphs.len());
        let mut pen = 0_i32;
        for (mask, expected) in masks.iter().zip(&reference.glyphs) {
            assert_eq!(i32::from(mask.placement.glyph_id), expected[0]);
            assert!(
                (mask.placement.origin[0] - f64::from((pen + expected[5]) as f32 * scale)).abs()
                    < 0.001
            );
            assert!(
                (mask.placement.origin[1] + f64::from(expected[6] as f32 * scale)).abs() < 0.001
            );
            assert!(mask.coverage.iter().any(|&alpha| alpha != 0));
            pen += expected[3];
        }
        count += 1;
    }
    assert_eq!(count, names.len());
}

#[test]
fn missing_font_coverage_and_unsupported_scripts_keep_explicit_refusals() {
    let font = Font::parse_static(FACE).unwrap();
    let arabic = ShapeOptions {
        script: *b"arab",
        direction: Direction::RightToLeft,
        ..ShapeOptions::default()
    };
    // This production Arabic face has no ASCII punctuation. Do not invent it,
    // alter the fixture, or silently substitute another face to pass the test.
    for text in ["(ب)", "[ب]", "ب!"] {
        assert_eq!(
            font.shape(text, &arabic).unwrap_err().kind,
            ShapeErrorKind::MissingGlyph
        );
    }
    assert_eq!(
        font.shape("abc", &ShapeOptions::default())
            .unwrap_err()
            .kind,
        ShapeErrorKind::MissingGlyph
    );
    for text in ["א", "ب\u{2067}", "ب\u{202e}"] {
        assert_eq!(
            font.shape(text, &arabic).unwrap_err().kind,
            ShapeErrorKind::UnsupportedScript
        );
    }
    assert_eq!(
        font.shape(
            "ب",
            &ShapeOptions {
                direction: Direction::LeftToRight,
                ..arabic
            }
        )
        .unwrap_err()
        .kind,
        ShapeErrorKind::UnsupportedScript
    );
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn table_range(bytes: &[u8], tag: &[u8; 4]) -> (usize, usize) {
    let record = (0..usize::from(u16_at(bytes, 4)))
        .map(|index| 12 + index * 16)
        .find(|&at| &bytes[at..at + 4] == tag)
        .unwrap();
    (
        u32::from_be_bytes(bytes[record + 8..record + 12].try_into().unwrap()) as usize,
        u32::from_be_bytes(bytes[record + 12..record + 16].try_into().unwrap()) as usize,
    )
}

fn lookup_at(bytes: &[u8], tag: &[u8; 4], index: usize) -> usize {
    let (base, _) = table_range(bytes, tag);
    let list = base + usize::from(u16_at(bytes, base + 8));
    assert!(index < usize::from(u16_at(bytes, list)));
    list + usize::from(u16_at(bytes, list + 2 + index * 2))
}

fn class_value_at(bytes: &[u8], definition: usize, glyph: u16) -> usize {
    match u16_at(bytes, definition) {
        1 => {
            let start = u16_at(bytes, definition + 2);
            let count = u16_at(bytes, definition + 4);
            assert!((start..start + count).contains(&glyph));
            definition + 6 + usize::from(glyph - start) * 2
        }
        2 => (0..usize::from(u16_at(bytes, definition + 2)))
            .map(|index| definition + 4 + index * 6)
            .find(|&at| (u16_at(bytes, at)..=u16_at(bytes, at + 2)).contains(&glyph))
            .map(|at| at + 4)
            .unwrap(),
        other => panic!("unexpected fixture ClassDef format {other}"),
    }
}

#[test]
fn inconsistent_gdef_classes_and_filtering_sets_have_explicit_errors() {
    let (gdef, length) = table_range(FACE, b"GDEF");
    let sets = gdef + usize::from(u16_at(FACE, gdef + 12));
    assert_eq!(u16_at(FACE, sets), 1);
    let set_count = u16_at(FACE, sets + 2);
    assert_eq!(set_count, 2);
    let lookup = lookup_at(FACE, b"GPOS", 2);
    assert_eq!(u16_at(FACE, lookup), 6);
    assert_eq!(u16_at(FACE, lookup + 2), 0x10);
    let set_index = lookup + 6 + usize::from(u16_at(FACE, lookup + 4)) * 2;
    assert_eq!(u16_at(FACE, set_index), 0);
    let classes = gdef + usize::from(u16_at(FACE, gdef + 4));
    let font = Font::parse_static(FACE).unwrap();
    let beh_class = class_value_at(FACE, classes, font.glyph_index('ب'));
    assert_eq!(u16_at(FACE, beh_class), 1);
    let options = ShapeOptions {
        script: *b"arab",
        direction: Direction::RightToLeft,
        ..ShapeOptions::default()
    };
    // Only in-memory copies change. Each case isolates one rejected field in
    // the newly admitted GDEF/lookup path; the original face stays intact.
    for (name, at, replacement) in [
        (
            "absent filtering sets",
            gdef + 12,
            0_u16.to_be_bytes().to_vec(),
        ),
        (
            "out-of-range filtering set",
            set_index,
            set_count.to_be_bytes().to_vec(),
        ),
        (
            "coverage outside GDEF",
            sets + 4,
            (length as u32).to_be_bytes().to_vec(),
        ),
        (
            "invalid glyph class",
            beh_class,
            5_u16.to_be_bytes().to_vec(),
        ),
    ] {
        let mut bytes = FACE.to_vec();
        bytes[at..at + replacement.len()].copy_from_slice(&replacement);
        let changed = Font::parse(bytes).unwrap();
        let error = changed.shape("بََِب", &options).unwrap_err();
        assert_eq!(error.kind, ShapeErrorKind::MalformedFont, "{name}");
        assert_eq!(error.table, Some(*b"GDEF"), "{name}");
        assert!(error.offset.is_some(), "{name}");
    }
}

#[test]
fn reserved_lookup_flags_remain_unsupported_in_both_layout_tables() {
    let options = ShapeOptions {
        script: *b"arab",
        direction: Direction::RightToLeft,
        ..ShapeOptions::default()
    };
    // GSUB 2 is the default ccmp lookup; GPOS 2 is the default mkmk lookup.
    for tag in [*b"GSUB", *b"GPOS"] {
        let at = lookup_at(FACE, &tag, 2) + 2;
        let original = u16_at(FACE, at);
        for reserved in [0x20, 0x40, 0x80] {
            let mut bytes = FACE.to_vec();
            bytes[at..at + 2].copy_from_slice(&(original | reserved).to_be_bytes());
            let font = Font::parse(bytes).unwrap();
            let error = font.shape("بََِب", &options).unwrap_err();
            assert_eq!(error.kind, ShapeErrorKind::UnsupportedLookup);
            assert_eq!(error.table, Some(tag));
            assert_eq!(error.offset, Some(at - table_range(FACE, &tag).0));
        }
    }
}

#[test]
fn production_lookup_work_consumes_one_shared_budget_across_calls() {
    let font = Font::parse_static(FACE).unwrap();
    let second_font = Font::parse(FACE.to_vec()).unwrap();
    let options = ShapeOptions {
        script: *b"arab",
        direction: Direction::RightToLeft,
        ..ShapeOptions::default()
    };
    for (name, mut budget) in [
        ("operations", ShapeBudget::with_limits(256, 2_000_000)),
        ("table reads", ShapeBudget::with_limits(1_000_000, 65_536)),
    ] {
        font.shape_budgeted("بََِب", &options, &mut budget).unwrap();
        let mut exhausted = false;
        for _ in 0..512 {
            match font.shape_budgeted("بََِب", &options, &mut budget) {
                Ok(_) => {}
                Err(error) => {
                    assert_eq!(error.kind, ShapeErrorKind::BudgetExceeded, "{name}");
                    exhausted = true;
                    break;
                }
            }
        }
        assert!(exhausted, "{name} allowance was silently renewed");
        // Neither an unsuccessful call nor another Font restores spent work.
        assert_eq!(
            second_font
                .shape_budgeted("ب", &options, &mut budget)
                .unwrap_err()
                .kind,
            ShapeErrorKind::BudgetExceeded,
            "{name}",
        );
    }
}

#[test]
fn arabic_punctuation_levels_match_independent_fribidi() {
    // Independently checked with FriBidi 1.0.16 fribidi_log2vis, explicit LTR
    // and RTL bases. Comma is CS; semicolon/question mark are AL and affect
    // the level of following European digits through W2, even next to Latin.
    for (text, ltr, rtl) in [
        ("a،12b", "00000", "22222"),
        ("a؛12b", "01220", "21222"),
        ("a؟12b", "01220", "21222"),
        ("١٢،٣٤", "22222", "22222"),
        ("ب،12", "1122", "1122"),
        ("12؛34", "00122", "22122"),
        ("12؟34", "00122", "22122"),
        ("ب، ب", "1111", "1111"),
        ("نعم؛ نعم", "11111111", "11111111"),
        ("كيف الحال؟", "1111111111", "1111111111"),
    ] {
        for (base, expected) in [(Direction::LeftToRight, ltr), (Direction::RightToLeft, rtl)] {
            let mut actual = vec![0; text.encode_utf16().count()];
            for span in directional_spans(text, base).unwrap() {
                assert_eq!(
                    text[span.byte_range].encode_utf16().count(),
                    span.utf16_range.len()
                );
                actual[span.utf16_range].fill(b'0' + span.level);
            }
            assert_eq!(actual, expected.as_bytes(), "{text:?} {base:?}");
        }
    }
}
