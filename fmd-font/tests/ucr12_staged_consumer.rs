//! FrankenOS UCR-12 staged public-interface consumer tests.
//!
//! Separates UCR-12 admission strictly by FrankenOS gate so neither G3 (RTL
//! shaping/bidi/selection) nor G4 (broader script/control corpus) blocks G2
//! (bounded quadratic `glyf` + cubic CFF1 outline export):
//!
//! - Stage G2 (`ucr12_g2_*`): outline export with units, endpoints, signed-area
//!   winding against FontTools 4.61.1 vectors, and corrupt-contour negative
//!   controls. Zero shaping, bidi, or `bundled-faces` dependency.
//! - Stage G3 (`ucr12_g3_*`): bounded `latn` + `arab` RTL shaping (HarfBuzz
//!   reference vectors), mixed-direction bidi resolution (FriBidi vectors),
//!   combining marks, visual cursor motion, and logical<->visual selection
//!   round-trips, plus G3 negative controls.
//! - Stage G4 (`ucr12_g4_*`): explicit inventory of unsupported G4 scripts and
//!   explicit bidi formatting controls, proving deterministic structured
//!   refusals and confirming G4 shaping scope never blocks G2 outline export.
//!
//! Replay:
//!   cargo test --locked -p fmd-font --test ucr12_staged_consumer
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_font::CaretAffinity::{Leading, Trailing};
use fmd_font::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
use fmd_font::cff::Command;
use fmd_font::outline::{OutlineError, Point, Segment};
use fmd_font::shaping::{ShapeErrorKind, ShapeOptions};
use fmd_font::text_run::bidi::{
    BidiLine, BidiParagraph, LineError, MAX_LINE_RUNS, MAX_LINE_SCALARS, directional_spans,
};
use fmd_font::{Direction, Font, FontId, FontOrigin, SubsetErrorKind};

const PLEX_TTF: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const CMUNRM_TTF: &[u8] = include_bytes!("../fonts/computer-modern/cmunrm.ttf");
const CID_F0_OTF: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat0.otf");
const CID_F3_OTF: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat3.otf");
const FONT_SHELL_TTF: &[u8] = include_bytes!("../fonts/test-collection/FmdCollectionTrueType.ttf");
const SHAPING_TTF: &[u8] = include_bytes!("../fonts/test-shaping/FmdShaping.ttf");
const BIDI_TTF: &[u8] = include_bytes!("../fonts/test-bidi/FmdBidi.ttf");
const PARAGRAPH_TSV: &str = include_str!("../fonts/test-bidi/paragraph-reference.tsv");
const NOTO_NASKH_TTF: &[u8] =
    include_bytes!("../fonts/test-noto-naskh/NotoNaskhArabic-Regular.ttf");
const NOTO_NASKH_TSV: &str = include_str!("../fonts/test-noto-naskh/harfbuzz-reference.tsv");
const NOTO_KUFI_TTF: &[u8] = include_bytes!("../fonts/test-noto-kufi/NotoKufiArabic-Regular.ttf");
const NOTO_KUFI_TSV: &str = include_str!("../fonts/test-noto-kufi/harfbuzz-reference.tsv");

fn replace_sfnt_table(bytes: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap());
    let record = (0..usize::from(count))
        .map(|i| 12 + i * 16)
        .find(|&at| &bytes[at..at + 4] == tag)
        .expect("fixture must contain table");
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let offset = u32::try_from(bytes.len()).unwrap();
    bytes.extend_from_slice(data);
    bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    bytes[record + 12..record + 16]
        .copy_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
}

fn font_with_single_glyf(glyph: &[u8]) -> Font {
    let mut bytes = FONT_SHELL_TTF.to_vec();
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap());
    let head_rec = (0..usize::from(count))
        .map(|i| 12 + i * 16)
        .find(|&at| &bytes[at..at + 4] == b"head")
        .expect("head table");
    let head = u32::from_be_bytes(bytes[head_rec + 8..head_rec + 12].try_into().unwrap()) as usize;
    bytes[head + 50..head + 52].copy_from_slice(&1u16.to_be_bytes());
    let mut loca = 0u32.to_be_bytes().to_vec();
    let end = u32::try_from(glyph.len()).unwrap();
    for _ in 0..4 {
        loca.extend_from_slice(&end.to_be_bytes());
    }
    replace_sfnt_table(&mut bytes, b"glyf", glyph);
    replace_sfnt_table(&mut bytes, b"loca", &loca);
    Font::parse(bytes).unwrap()
}

fn verify_harfbuzz_tsv(face_bytes: &'static [u8], tsv: &str, expected_cases: usize) -> usize {
    let font = Font::parse_static(face_bytes).unwrap();
    let mut count = 0usize;
    for line in tsv.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<_> = line.split('\t').collect();
        assert_eq!(cols.len(), 5);
        assert_eq!(cols[1], "arab");
        let direction = match cols[2] {
            "ltr" => Ltr,
            "rtl" => Rtl,
            other => panic!("unexpected direction {other}"),
        };
        let expected: Vec<[i32; 7]> = cols[4]
            .split(';')
            .map(|rec| {
                rec.split(',')
                    .map(|v| v.parse::<i32>().unwrap())
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap()
            })
            .collect();
        let run = font
            .shape(
                cols[3],
                &ShapeOptions {
                    script: *b"arab",
                    direction,
                    ..ShapeOptions::default()
                },
            )
            .unwrap_or_else(|e| panic!("{}: {e}", cols[0]));
        assert_eq!(run.logical_text(), cols[3], "{}", cols[0]);
        assert_eq!(run.direction, direction, "{}", cols[0]);
        let observed: Vec<[i32; 7]> = run
            .glyphs
            .iter()
            .map(|g| {
                [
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
        assert_eq!(observed, expected, "{}", cols[0]);
        count += 1;
    }
    assert_eq!(count, expected_cases);
    count
}

// ===========================================================================
// Stage G2 (UCR-12a): Bounded quadratic glyf + cubic CFF1 outline export
// ===========================================================================

#[test]
fn ucr12_g2_quadratic_and_cubic_outlines_match_independent_vectors() {
    // Quadratic vector 1: IBM Plex Sans 'o' (FontTools 4.61.1 RecordingPen + AreaPen).
    let plex = Font::parse_static(PLEX_TTF).unwrap();
    let o_plex = plex.glyph_outline(plex.glyph_index('o')).unwrap();
    assert_eq!(
        (plex.units_per_em, o_plex.advance, o_plex.lsb),
        (1000, 560, 47)
    );
    assert_eq!(o_plex.contours.len(), 2);
    assert_eq!(o_plex.contours[0].start, Point { x: 280.0, y: -12.0 });
    assert_eq!(o_plex.contours[1].start, Point { x: 280.0, y: 59.0 });
    assert_eq!(
        o_plex.contours[0].segments[0],
        Segment::Quad {
            ctrl: Point { x: 228.0, y: -12.0 },
            to: Point { x: 185.0, y: 7.0 },
        }
    );
    assert!((o_plex.contours[0].signed_area() + 202_875.541_666_666_7).abs() < 1e-7);
    assert!((o_plex.contours[1].signed_area() - 99_917.333_333_333_34).abs() < 1e-7);

    // Quadratic vector 2: Computer Modern 'o' (implied off-curve midpoints + winding signs).
    let cm = Font::parse_static(CMUNRM_TTF).unwrap();
    let o_cm = cm.glyph_outline(cm.glyph_index('o')).unwrap();
    assert_eq!((cm.units_per_em, o_cm.advance, o_cm.lsb), (2048, 1024, 57));
    assert_eq!(o_cm.contours.len(), 2);
    assert_eq!(
        o_cm.contours[0].segments[0],
        Segment::Quad {
            ctrl: Point { x: 698.0, y: 918.0 },
            to: Point { x: 831.5, y: 776.5 },
        }
    );
    assert!(
        o_cm.contours[0].signed_area() < 0.0,
        "outer contour must be CW"
    );
    assert!(
        o_cm.contours[1].signed_area() > 0.0,
        "inner counter must be CCW"
    );

    // Cubic vectors 3 & 4: CID CFF1 FDSelect format 0 & format 3 '日' (FontTools AreaPen = -24000).
    for cff_bytes in [CID_F0_OTF, CID_F3_OTF] {
        let font = Font::parse_static(cff_bytes).unwrap();
        let gid = font.glyph_index('日');
        assert_eq!(gid, 3);
        let outline = font.cff_outline(gid).unwrap();
        assert_eq!(
            (font.units_per_em, outline.advance, outline.lsb),
            (1000, 600, 0)
        );
        assert_eq!(
            outline.commands,
            [
                Command::Move(Point { x: 0.0, y: 0.0 }),
                Command::Curve(
                    Point { x: 0.0, y: 200.0 },
                    Point { x: 200.0, y: 200.0 },
                    Point { x: 200.0, y: 0.0 },
                ),
                Command::Close,
            ]
        );
        let areas = outline.contour_signed_areas().unwrap();
        assert_eq!(areas.len(), 1);
        assert!((areas[0] + 24_000.0).abs() < 1e-7);
        assert_eq!(font.cff_glyph_bbox(gid).unwrap(), Some([0, 0, 200, 150]));
    }
}

#[test]
fn ucr12_g2_negative_controls_reject_corrupt_contours_and_wrong_format() {
    // 1. Corrupt glyf duplicate contour ends [2, 2].
    let mut bad_glyf = 2i16.to_be_bytes().to_vec();
    for coord in [0i16, 0, 200, 200] {
        bad_glyf.extend_from_slice(&coord.to_be_bytes());
    }
    bad_glyf.extend_from_slice(&2u16.to_be_bytes());
    bad_glyf.extend_from_slice(&2u16.to_be_bytes());
    bad_glyf.extend_from_slice(&0u16.to_be_bytes());
    bad_glyf.extend_from_slice(&[1, 1, 1]);
    for delta in [0i16, 100, 100, 0, 200, -200] {
        bad_glyf.extend_from_slice(&delta.to_be_bytes());
    }
    let bad_contour_font = font_with_single_glyf(&bad_glyf);
    assert_eq!(
        bad_contour_font.glyph_outline(0),
        Err(OutlineError::Malformed)
    );
    let sub_err = bad_contour_font.try_subset_glyphs(&[0], &[]).unwrap_err();
    assert_eq!(sub_err.kind, SubsetErrorKind::Malformed);
    assert_eq!(sub_err.table, *b"glyf");

    // 2. Truncated glyf header (5 bytes < 10-byte sfnt glyph header).
    let truncated_font = font_with_single_glyf(&[0; 5]);
    assert_eq!(
        truncated_font.glyph_outline(0),
        Err(OutlineError::Malformed)
    );

    // 3. Corrupt CFF1 cubic charstring: rlineto before any rmoveto.
    let mut bad_cff = CID_F0_OTF.to_vec();
    let program = [28, 0, 0, 28, 0, 0, 21, 28, 255, 150, 10, 14];
    let at = bad_cff
        .windows(program.len())
        .position(|w| w == program)
        .expect("glyph 3 charstring");
    bad_cff[at + 6] = 5;
    let cff_font = Font::parse(bad_cff).unwrap();
    let err = cff_font.cff_outline(3).unwrap_err();
    assert_eq!(err.kind, SubsetErrorKind::Malformed);
    assert_eq!(err.table, *b"CFF ");
    assert_eq!(err.glyph, Some(3));

    // 4. Cross-format mismatch: CFF-only font queried through TrueType glyf decoder.
    let valid_cff = Font::parse_static(CID_F3_OTF).unwrap();
    assert_eq!(
        valid_cff.glyph_outline(3),
        Err(OutlineError::NoGlyfOutlines)
    );

    // 5. CffOutline::contour_signed_areas rejects drawing before Move and non-finite coordinates,
    //    and is translation-invariant for closed contours.
    let unstarted = fmd_font::cff::CffOutline {
        commands: vec![Command::Line(Point { x: 10.0, y: 0.0 })],
        advance: 100,
        lsb: 0,
    };
    assert_eq!(
        unstarted.contour_signed_areas().unwrap_err().kind,
        SubsetErrorKind::Malformed
    );
    let non_finite = fmd_font::cff::CffOutline {
        commands: vec![
            Command::Move(Point { x: 0.0, y: 0.0 }),
            Command::Line(Point {
                x: f64::NAN,
                y: 0.0,
            }),
            Command::Close,
        ],
        advance: 100,
        lsb: 0,
    };
    assert_eq!(
        non_finite.contour_signed_areas().unwrap_err().kind,
        SubsetErrorKind::Malformed
    );
    let shifted_arch = fmd_font::cff::CffOutline {
        commands: vec![
            Command::Move(Point {
                x: 1000.0,
                y: -500.0,
            }),
            Command::Curve(
                Point {
                    x: 1000.0,
                    y: -300.0,
                },
                Point {
                    x: 1200.0,
                    y: -300.0,
                },
                Point {
                    x: 1200.0,
                    y: -500.0,
                },
            ),
            Command::Close,
        ],
        advance: 600,
        lsb: 0,
    };
    let shifted_areas = shifted_arch.contour_signed_areas().unwrap();
    assert_eq!(shifted_areas.len(), 1);
    assert!((shifted_areas[0] + 24_000.0).abs() < 1e-7);
}

// ===========================================================================
// Stage G3 (UCR-12b): RTL shaping, bidi layout, cursor & selection round-trips
// ===========================================================================

#[test]
fn ucr12_g3_rtl_shaping_matches_harfbuzz_reference_corpus() {
    let naskh_cases = verify_harfbuzz_tsv(NOTO_NASKH_TTF, NOTO_NASKH_TSV, 60);
    let kufi_cases = verify_harfbuzz_tsv(NOTO_KUFI_TTF, NOTO_KUFI_TSV, 45);
    assert_eq!(naskh_cases + kufi_cases, 105);
}

#[test]
fn ucr12_g3_bidi_layout_cursor_motion_and_selection_round_trip() {
    // 1. FriBidi wrapped-paragraph resolution (560 cases).
    let mut para_cases = 0usize;
    for row in PARAGRAPH_TSV.lines().filter(|r| !r.starts_with('#')) {
        let f: Vec<_> = row.split('\t').collect();
        let text = f[1];
        let dir = if f[0] == "ltr" { Ltr } else { Rtl };
        let para = BidiParagraph::new(text, dir).unwrap();
        let mut offsets: Vec<_> = text.char_indices().map(|(b, _)| b).collect();
        offsets.push(text.len());
        let start: usize = f[2].parse().unwrap();
        let end: usize = f[3].parse().unwrap();
        let mut levels = vec![b'?'; offsets.len() - 1];
        for span in para.logical_spans() {
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
        }
        assert_eq!(levels, f[4].as_bytes(), "paragraph {row}");
        let mut order = Vec::new();
        for span in para.visual_spans(offsets[start]..offsets[end]).unwrap() {
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
            let mut idx: Vec<_> = span.utf16_range.collect();
            if span.level % 2 == 1 {
                idx.reverse();
            }
            order.extend(idx);
        }
        assert_eq!(&levels[start..end], f[5].as_bytes(), "line {row}");
        let expected: Vec<usize> = f[6].split(',').map(|s| s.parse().unwrap()).collect();
        assert_eq!(order, expected, "order {row}");
        para_cases += 1;
    }
    assert_eq!(para_cases, 560);

    // 2. Mixed-direction shaping, combining marks, visual cursor stepping, and
    //    logical<->visual caret/hit-test/selection round-trips.
    let font = Font::parse_static(SHAPING_TTF).unwrap();
    let line = BidiLine::shape(
        &font,
        "aبَبb",
        Ltr,
        FontId::new(12),
        FontOrigin::BundledFace,
        10.0,
    )
    .unwrap();
    assert_eq!(line.caret_at_byte(1, Leading).unwrap().visual_x, 15.0);
    assert_eq!(line.caret_at_byte(1, Trailing).unwrap().visual_x, 5.0);
    let rects = line.selection_rects(0..3, 12.0, 13.0);
    assert_eq!(
        rects.iter().map(|r| (r.x, r.width)).collect::<Vec<_>>(),
        [(0.0, 5.0), (10.0, 5.0)]
    );

    for (dir, start, expected_steps) in [
        (Ltr, 0, [(1, 5.0), (5, 10.0), (1, 15.0), (8, 20.0)]),
        (Rtl, 8, [(7, 15.0), (5, 10.0), (7, 5.0), (0, 0.0)]),
    ] {
        let mut pos = line.caret_at_byte(start, Leading).unwrap();
        for (byte, x) in expected_steps {
            pos = line
                .move_visual(pos.byte_offset, pos.affinity, dir)
                .unwrap();
            assert_eq!((pos.byte_offset, pos.visual_x), (byte, x));
            assert_eq!(
                line.caret_at_utf16(pos.utf16_offset, pos.affinity),
                Some(pos)
            );
        }
        assert!(
            line.move_visual(pos.byte_offset, pos.affinity, dir)
                .is_none()
        );
    }

    // Round-trip hit-testing on wrapped paragraph lines with marks & numerals.
    let bidi_font = Font::parse_static(BIDI_TTF).unwrap();
    for text in ["a\u{301}بَبfi", "a بَب ١٢.٣ fi", "ب ab ب"] {
        for base in [Direction::LeftToRight, Direction::RightToLeft] {
            let p = BidiParagraph::new(text, base).unwrap();
            let shaped = p
                .shape_line(
                    &bidi_font,
                    0..text.len(),
                    FontId::new(13),
                    FontOrigin::BundledFace,
                    16.0,
                )
                .unwrap();
            for part in shaped.visual_runs() {
                for cluster in &part.run.clusters {
                    let mid = part.origin_x + cluster.x_start + 0.5 * cluster.advance();
                    let hit = shaped.hit_test(mid);
                    assert!(hit.is_exact);
                    assert_eq!(
                        shaped.caret_at_byte(hit.caret.byte_offset, hit.caret.affinity),
                        Some(hit.caret)
                    );
                    assert_eq!(
                        shaped.caret_at_utf16(hit.caret.utf16_offset, hit.caret.affinity),
                        Some(hit.caret)
                    );
                }
            }
        }
    }

    // G3 negative controls: missing glyph, invalid geometry, scalar/run budget.
    assert!(matches!(
        BidiLine::shape(&font, "بaZ", Rtl, FontId::new(12), FontOrigin::BundledFace, 10.0),
        Err(LineError::Shape(e)) if e.kind == ShapeErrorKind::MissingGlyph && e.text_offset == Some(3)
    ));
    assert_eq!(
        BidiLine::shape(
            &font,
            "a",
            Ltr,
            FontId::new(12),
            FontOrigin::BundledFace,
            f32::NAN
        ),
        Err(LineError::InvalidGeometry)
    );
    assert_eq!(
        directional_spans(&"a".repeat(MAX_LINE_SCALARS + 1), Ltr),
        Err(LineError::BudgetExceeded)
    );
    assert_eq!(
        directional_spans(&"aب".repeat(MAX_LINE_RUNS / 2 + 1), Ltr),
        Err(LineError::BudgetExceeded)
    );
}

// ===========================================================================
// Stage G4 (UCR-12b deferred gap tracking): Unsupported scripts & controls
// ===========================================================================

#[test]
fn ucr12_g4_unsupported_scripts_and_controls_are_tracked_without_blocking_g2() {
    let font = Font::parse_static(SHAPING_TTF).unwrap();

    // Every G4 script / explicit bidi control outside G3's bounded latn+arab
    // contract must fail closed with structured LineError::Unsupported rather
    // than silently misordering or dropping characters.
    let g4_deferred: &[(&str, char)] = &[
        ("hebr", 'א'),
        ("deva", 'ह'),
        ("hani", '中'),
        ("thai", 'ก'),
        ("hang", '한'),
        ("cyrl", 'Д'),
        ("grek", 'Ω'),
        ("bidi-rli", '\u{2067}'),
        ("bidi-rle", '\u{202b}'),
        ("zwj", '\u{200d}'),
        ("zwnj", '\u{200c}'),
        ("non-ascii-bracket", '〈'),
    ];
    for &(label, scalar) in g4_deferred {
        let text = format!("ب{scalar}a");
        assert_eq!(
            BidiLine::shape(
                &font,
                &text,
                Ltr,
                FontId::new(12),
                FontOrigin::BundledFace,
                10.0
            ),
            Err(LineError::Unsupported { byte: 2, scalar }),
            "G4 gap `{label}` must return LineError::Unsupported at byte 2"
        );
    }

    // Explicit script tags beyond latn/arab also return structured ShapeError.
    for tag in [
        *b"hebr", *b"deva", *b"hani", *b"thai", *b"hang", *b"cyrl", *b"grek",
    ] {
        let err = font
            .shape(
                "a",
                &ShapeOptions {
                    script: tag,
                    direction: Ltr,
                    ..ShapeOptions::default()
                },
            )
            .unwrap_err();
        assert_eq!(err.kind, ShapeErrorKind::UnsupportedScript);
    }

    // Stage separation proof: G4 shaping refusal of Han ('日') does NOT prevent
    // G2 cubic CFF1 outline extraction of the exact same codepoint.
    assert_eq!(
        directional_spans("日", Ltr),
        Err(LineError::Unsupported {
            byte: 0,
            scalar: '日'
        })
    );
    let cff_font = Font::parse_static(CID_F3_OTF).unwrap();
    let outline = cff_font.cff_outline(cff_font.glyph_index('日')).unwrap();
    assert_eq!(outline.contour_signed_areas().unwrap(), vec![-24_000.0]);
}
