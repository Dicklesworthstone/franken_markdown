//! Public outline boundaries, with independently specified quadratic and cubic
//! geometry. No renderer, subset, or private decoder provides the expected path.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_font::{
    Font, SubsetErrorKind,
    cff::Command,
    outline::{Contour, OutlineError, Point, Segment},
};

const QUADRATIC: &[u8] = include_bytes!("../fonts/computer-modern/cmunrm.ttf");
const CUBIC: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat0.otf");
const CUBIC_RANGE: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat3.otf");
const FONT_SHELL: &[u8] = include_bytes!("../fonts/test-collection/FmdCollectionTrueType.ttf");

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn quads(start: [f64; 2], segments: &[[f64; 4]]) -> Contour {
    Contour {
        start: point(start[0], start[1]),
        segments: segments
            .iter()
            .map(|&[cx, cy, x, y]| Segment::Quad {
                ctrl: point(cx, cy),
                to: point(x, y),
            })
            .collect(),
    }
}

#[test]
fn exported_quadratics_preserve_real_controls_and_implied_midpoints() {
    let font = Font::parse_static(QUADRATIC).unwrap();
    let gid = font.glyph_index('o');
    assert_eq!(gid, 82);
    let outline = font.glyph_outline(gid).unwrap();
    assert_eq!((outline.advance, outline.lsb), (1024, 57));
    // Independently decoded with FontTools 4.61.1 RecordingPen. Adjacent
    // off-curve controls imply the exact half-unit anchors listed here.
    assert_eq!(
        outline.contours,
        [
            quads(
                [512.0, 918.0],
                &[
                    [698.0, 918.0, 831.5, 776.5],
                    [965.0, 635.0, 965.0, 438.0],
                    [965.0, 245.0, 830.5, 111.0],
                    [696.0, -23.0, 510.0, -23.0],
                    [328.0, -23.0, 192.5, 110.5],
                    [57.0, 244.0, 57.0, 438.5],
                    [57.0, 633.0, 189.5, 775.5],
                    [322.0, 918.0, 512.0, 918.0],
                ],
            ),
            quads(
                [227.0, 455.0],
                &[
                    [227.0, 256.0, 279.0, 166.0],
                    [359.0, 29.0, 512.0, 29.0],
                    [588.0, 29.0, 651.5, 70.0],
                    [715.0, 111.0, 750.0, 180.0],
                    [795.0, 270.0, 795.0, 455.0],
                    [795.0, 652.0, 741.0, 739.0],
                    [661.0, 872.0, 510.0, 872.0],
                    [444.0, 872.0, 379.5, 837.5],
                    [315.0, 803.0, 276.0, 735.0],
                    [227.0, 645.0, 227.0, 455.0],
                ],
            ),
        ]
    );
}

#[test]
fn exported_cubics_preserve_both_controls_without_quadratic_approximation() {
    // Original fixture geometry and FontTools oracle are documented in
    // fonts/test-cid-cff. Both FDSelect encodings select the same curve.
    for bytes in [CUBIC, CUBIC_RANGE] {
        let font = Font::parse_static(bytes).unwrap();
        let outline = font.cff_outline(3).unwrap();
        assert_eq!((outline.advance, outline.lsb), (600, 0));
        assert_eq!(
            outline.commands,
            [
                Command::Move(point(0.0, 0.0)),
                Command::Curve(point(0.0, 200.0), point(200.0, 200.0), point(200.0, 0.0)),
                Command::Close,
            ]
        );
        // The ink reaches y=150, not the y=200 control-point envelope.
        assert_eq!(font.cff_glyph_bbox(3).unwrap(), Some([0, 0, 200, 150]));
    }
}

fn table_record(bytes: &[u8], tag: &[u8; 4]) -> usize {
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap());
    (0..usize::from(count))
        .map(|index| 12 + index * 16)
        .find(|&at| bytes[at..at + 4] == *tag)
        .expect("fixture contains the requested table")
}

fn replace_table(bytes: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    let record = table_record(bytes, tag);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let offset = u32::try_from(bytes.len()).unwrap();
    bytes.extend_from_slice(data);
    bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    bytes[record + 12..record + 16]
        .copy_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
}

fn font_with_glyphs(glyphs: &[Vec<u8>]) -> Font {
    // Reuse the independently authored sfnt directory/metrics/cmap. Only
    // glyf and loca are replaced; the four source glyph slots remain valid.
    assert!(glyphs.len() <= 4);
    let mut bytes = FONT_SHELL.to_vec();
    let head_record = table_record(&bytes, b"head");
    let head = u32::from_be_bytes(bytes[head_record + 8..head_record + 12].try_into().unwrap());
    let head = usize::try_from(head).unwrap();
    bytes[head + 50..head + 52].copy_from_slice(&1u16.to_be_bytes());
    let mut glyf = Vec::new();
    let mut loca = 0u32.to_be_bytes().to_vec();
    for index in 0..4 {
        if let Some(glyph) = glyphs.get(index) {
            glyf.extend_from_slice(glyph);
        }
        loca.extend_from_slice(&u32::try_from(glyf.len()).unwrap().to_be_bytes());
    }
    replace_table(&mut bytes, b"glyf", &glyf);
    replace_table(&mut bytes, b"loca", &loca);
    Font::parse(bytes).unwrap()
}

fn simple_glyph(ends: &[u16], points: &[(i16, i16, bool)]) -> Vec<u8> {
    let mut bytes = i16::try_from(ends.len()).unwrap().to_be_bytes().to_vec();
    // The fixture's control envelope is x=0..500, y=0..200.
    for coordinate in [0i16, 0, 500, 200] {
        bytes.extend_from_slice(&coordinate.to_be_bytes());
    }
    for end in ends {
        bytes.extend_from_slice(&end.to_be_bytes());
    }
    bytes.extend_from_slice(&0u16.to_be_bytes()); // no instructions
    bytes.extend(points.iter().map(|&(_, _, on_curve)| u8::from(on_curve)));
    for axis in [0, 1] {
        let mut previous = 0i16;
        for &(x, y, _) in points {
            let coordinate = if axis == 0 { x } else { y };
            bytes.extend_from_slice(&(coordinate - previous).to_be_bytes());
            previous = coordinate;
        }
    }
    bytes
}

#[test]
fn duplicate_contour_ends_are_rejected_by_outline_and_strict_subset() {
    let points = [
        (0, 0, true),
        (100, 200, false),
        (200, 0, true),
        (300, 0, true),
        (400, 200, false),
        (500, 0, true),
    ];
    let valid = font_with_glyphs(&[simple_glyph(&[2, 5], &points)]);
    assert_eq!(valid.glyph_outline(0).unwrap().contours.len(), 2);
    assert!(valid.try_subset_glyphs(&[0], &[]).is_ok());

    let corrupt = font_with_glyphs(&[simple_glyph(&[2, 2], &points)]);
    assert_eq!(corrupt.glyph_outline(0), Err(OutlineError::Malformed));
    let error = corrupt.try_subset_glyphs(&[0], &[]).unwrap_err();
    assert_eq!(error.kind, SubsetErrorKind::Malformed);
    assert_eq!(error.table, *b"glyf");
    assert_eq!(error.glyph, Some(0));
}

#[test]
fn empty_glyphs_require_either_no_bytes_or_a_complete_header() {
    for length in [0, 10] {
        let font = font_with_glyphs(&[vec![0; length]]);
        assert!(font.glyph_outline(0).unwrap().contours.is_empty());
    }
    for length in 1..10 {
        let font = font_with_glyphs(&[vec![0; length]]);
        assert_eq!(font.glyph_outline(0), Err(OutlineError::Malformed));
    }
    // Single-point contours are valid even though they have no drawable ink.
    let font = font_with_glyphs(&[simple_glyph(&[0, 1], &[(0, 0, true), (200, 0, true)])]);
    assert!(font.glyph_outline(0).unwrap().contours.is_empty());
}

#[test]
fn malformed_cubic_contours_fail_at_the_public_export_boundary() {
    let mut bytes = CUBIC.to_vec();
    // Glyph 3: 0 0 rmoveto -106 callsubr endchar. Change only rmoveto to
    // rlineto, so the otherwise-valid curve attempts drawing before a move.
    let program = [28, 0, 0, 28, 0, 0, 21, 28, 255, 150, 10, 14];
    let at = bytes
        .windows(program.len())
        .position(|data| data == program)
        .unwrap();
    bytes[at + 6] = 5;
    let font = Font::parse(bytes).unwrap();
    let error = font.cff_outline(3).unwrap_err();
    assert_eq!(error.kind, SubsetErrorKind::Malformed);
    assert_eq!(error.table, *b"CFF ");
    assert_eq!(error.glyph, Some(3));
}
