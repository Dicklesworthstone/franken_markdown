//! Real, unchanged Noto Naskh Arabic with default-feature HarfBuzz references.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_font::raster::{Grayscale, RasterOptions};
use fmd_font::shaping::{ShapeBudget, ShapeErrorKind, ShapeOptions, ShapedRun};
use fmd_font::{CaretAffinity, Direction, Font, FontId, FontOrigin, OwnedTextRun, TextRunContext};
use std::collections::BTreeMap;

const FACE: &[u8] = include_bytes!("../fonts/test-noto-naskh/NotoNaskhArabic-Regular.ttf");
const REFERENCES: &str = include_str!("../fonts/test-noto-naskh/harfbuzz-reference.tsv");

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
    assert_eq!(FACE.len(), 175_792);
    assert_eq!(font.units_per_em, 1000);
    assert_eq!(font.num_glyphs, 1602);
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
    assert_eq!(count, 60);
}

#[test]
fn contextual_zero_advance_parts_and_ligature_marks_retain_source_interaction_and_ink() {
    let font = Font::parse_static(FACE).unwrap();
    let id = FontId::from_font_data(FACE);
    let size = 18.0;
    let scale = size / f32::from(font.units_per_em);
    let names = [
        "lam_alef",
        "joined_lam_alef",
        "mark_before_joined_ligature",
        "joined_ligature_both_components",
        "allah_shadda_dagger",
        "allah_dagger_shadda",
        "decomposed_hamza_upper_stacked",
        "decomposed_hamza_lower_stacked",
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
            if right == left {
                // Naskh's contextual lam-alef retains a real, ink-bearing
                // alef glyph and source cluster with zero advance. Selection
                // does not invent a positive-width interval for that part.
                assert!(selected.is_empty());
            } else {
                assert_eq!(selected.len(), 1);
                assert!((selected[0].x - left as f32 * scale).abs() < 0.001);
                assert!((selected[0].width - (right - left) as f32 * scale).abs() < 0.001);
            }
            let leading = run.caret_at_byte(start, CaretAffinity::Leading).unwrap();
            let trailing = run.caret_at_byte(end, CaretAffinity::Trailing).unwrap();
            assert_eq!((leading.byte_offset, trailing.byte_offset), (start, end));
            assert!((leading.visual_x - right as f32 * scale).abs() < 0.001);
            assert!((trailing.visual_x - left as f32 * scale).abs() < 0.001);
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
    // The face has selected ASCII punctuation, but no brackets or question
    // mark. Keep that actual coverage boundary instead of substituting a face.
    for text in ["(ب)", "[ب]", "ب?"] {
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
    for text in ["א", "ب\u{2067}", "ب\u{202e}", "\u{0600}١٢"] {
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

fn lookup_at(bytes: &[u8], index: usize) -> usize {
    let (base, _) = table_range(bytes, b"GSUB");
    let list = base + usize::from(u16_at(bytes, base + 8));
    assert!(index < usize::from(u16_at(bytes, list)));
    list + usize::from(u16_at(bytes, list + 2 + index * 2))
}

fn lam_alef_context() -> usize {
    let lookup = lookup_at(FACE, 14);
    assert_eq!(u16_at(FACE, lookup), 6);
    assert_eq!(u16_at(FACE, lookup + 2), 8); // IgnoreMarks.
    let subtable = lookup + usize::from(u16_at(FACE, lookup + 6));
    assert_eq!(u16_at(FACE, subtable), 3);
    assert_eq!(u16_at(FACE, subtable + 2), 0); // Backtrack count.
    assert_eq!(u16_at(FACE, subtable + 4), 2); // Input count.
    assert_eq!(u16_at(FACE, subtable + 10), 0); // Lookahead count.
    assert_eq!(u16_at(FACE, subtable + 12), 2); // Action count.
    assert_eq!(u16_at(FACE, subtable + 14), 0);
    assert_eq!(u16_at(FACE, subtable + 16), 2);
    subtable
}

#[test]
fn contextual_and_multiple_tables_keep_typed_refusals() {
    let options = ShapeOptions {
        script: *b"arab",
        direction: Direction::RightToLeft,
        ..ShapeOptions::default()
    };
    let (gsub, length) = table_range(FACE, b"GSUB");
    let list = gsub + usize::from(u16_at(FACE, gsub + 8));
    let context = lam_alef_context();
    let multiple = lookup_at(FACE, 8);
    assert_eq!(u16_at(FACE, multiple), 2);
    let subtable = multiple + usize::from(u16_at(FACE, multiple + 6));
    assert_eq!(u16_at(FACE, subtable), 1);
    let sequence = subtable + usize::from(u16_at(FACE, subtable + 6));
    assert_eq!(u16_at(FACE, sequence), 2);
    // These edits affect temporary copies only. The positive oracle still
    // uses every unchanged table and feature in the complete production face.
    for (name, text, at, replacement, kind) in [
        (
            "input sequence outside matched context",
            "لا",
            context + 14,
            2,
            ShapeErrorKind::MalformedFont,
        ),
        (
            "nested lookup outside list",
            "لا",
            context + 16,
            u16_at(FACE, list),
            ShapeErrorKind::MalformedFont,
        ),
        (
            "null input coverage",
            "لا",
            context + 6,
            0,
            ShapeErrorKind::MalformedFont,
        ),
        (
            "input coverage outside GSUB",
            "لا",
            context + 6,
            u16::try_from(length).unwrap(),
            ShapeErrorKind::MalformedFont,
        ),
        (
            "invalid contextual format",
            "لا",
            context,
            0,
            ShapeErrorKind::MalformedFont,
        ),
        (
            "context format 1 remains unsupported",
            "لا",
            context,
            1,
            ShapeErrorKind::UnsupportedLookup,
        ),
        (
            "context format 2 remains unsupported",
            "لا",
            context,
            2,
            ShapeErrorKind::UnsupportedLookup,
        ),
        (
            "empty multiple substitution",
            "أ",
            sequence,
            0,
            ShapeErrorKind::MalformedFont,
        ),
    ] {
        let mut bytes = FACE.to_vec();
        bytes[at..at + 2].copy_from_slice(&replacement.to_be_bytes());
        let font = Font::parse(bytes).unwrap();
        let error = font.shape(text, &options).unwrap_err();
        assert_eq!(error.kind, kind, "{name}");
        assert_eq!(error.table, Some(*b"GSUB"), "{name}");
        assert!(error.offset.is_some(), "{name}");
    }
}

#[test]
fn recursive_context_is_stopped_by_the_shared_work_limits() {
    let action_lookup = lam_alef_context() + 16;
    let mut bytes = FACE.to_vec();
    // A self-reference is a small ordinary guard case: the existing lam-alef
    // match remains unchanged, and the nested action must stop at the bound.
    bytes[action_lookup..action_lookup + 2].copy_from_slice(&14_u16.to_be_bytes());
    let font = Font::parse(bytes).unwrap();
    let mut budget = ShapeBudget::with_limits(2048, 65_536);
    let error = font
        .shape_budgeted(
            "لا",
            &ShapeOptions {
                script: *b"arab",
                direction: Direction::RightToLeft,
                ..ShapeOptions::default()
            },
            &mut budget,
        )
        .unwrap_err();
    assert_eq!(error.kind, ShapeErrorKind::BudgetExceeded);
}
