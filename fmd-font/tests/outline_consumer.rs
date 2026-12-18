//! UCR-12a. Reproduce with cargo test -p fmd-font --test outline_consumer.
//! No bundled-faces feature, platform font discovery or shaping requirement.
//!
//! Independent vectors from FontTools 4.61.1: draw each cmap glyph from
//! TTFont(path).getGlyphSet() into a RecordingPen and replay each closed
//! contour into a fresh AreaPen. All coordinates below are y-up design units.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fmd_font::cff::Command;
use fmd_font::outline::{OutlineError, Point, Segment};
use fmd_font::{Font, SubsetErrorKind};

const PLEX: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const CID: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat3.otf");
const FONT_SHELL: &[u8] = include_bytes!("../fonts/test-collection/FmdCollectionTrueType.ttf");

#[test]
fn quadratic_preserves_the_outer_path_and_opposite_counter_winding() {
    let font = Font::parse(PLEX.to_vec()).unwrap();
    let glyph = font.glyph_outline(font.glyph_index('o')).unwrap();
    assert_eq!(
        (font.units_per_em, glyph.advance, glyph.lsb),
        (1000, 560, 47)
    );
    assert_eq!(glyph.contours.len(), 2);
    let outer = &glyph.contours[0];
    let inner = &glyph.contours[1];
    assert_eq!(outer.start, Point { x: 280.0, y: -12.0 });
    assert_eq!(inner.start, Point { x: 280.0, y: 59.0 });
    assert_eq!(
        outer.segments[0],
        Segment::Quad {
            ctrl: Point { x: 228.0, y: -12.0 },
            to: Point { x: 185.0, y: 7.0 },
        }
    );
    assert_eq!(outer.segments[3].to(), Point { x: 47.0, y: 258.0 });
    assert_eq!(outer.segments.last().unwrap().to(), outer.start);
    assert_eq!(inner.segments.last().unwrap().to(), inner.start);
    assert!((outer.signed_area() + 202875.5416666667).abs() < 1e-7);
    assert!((inner.signed_area() - 99917.33333333334).abs() < 1e-7);
}

#[test]
fn cubic_preserves_the_clockwise_arch_without_flattening() {
    let font = Font::parse(CID.to_vec()).unwrap();
    let gid = font.glyph_index('日');
    let glyph = font.cff_outline(gid).unwrap();
    assert_eq!(
        (font.units_per_em, glyph.advance, glyph.lsb),
        (1000, 600, 0)
    );
    // The directed control polygon fixes the winding, including the
    // implicit right-to-left closing edge. FontTools AreaPen signed area is -24000.
    assert_eq!(
        glyph.commands,
        [
            Command::Move(Point { x: 0.0, y: 0.0 }),
            Command::Curve(
                Point { x: 0.0, y: 200.0 },
                Point { x: 200.0, y: 200.0 },
                Point { x: 200.0, y: 0.0 }
            ),
            Command::Close,
        ]
    );
    let areas = glyph.contour_signed_areas().unwrap();
    assert_eq!(areas.len(), 1);
    assert!((areas[0] + 24_000.0).abs() < 1e-7);
    assert_eq!(font.cff_glyph_bbox(gid).unwrap(), Some([0, 0, 200, 150]));
}

fn replace_sfnt_table(bytes: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap());
    let record = (0..usize::from(count))
        .map(|index| 12 + index * 16)
        .find(|&at| bytes[at..at + 4] == *tag)
        .expect("fixture contains requested table");
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let offset = u32::try_from(bytes.len()).unwrap();
    bytes.extend_from_slice(data);
    bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    bytes[record + 12..record + 16]
        .copy_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
}

#[test]
fn corrupt_quadratic_and_cubic_contours_are_rejected_at_consumer_boundary() {
    // Negative control 1 (glyf): non-monotonic/duplicate endPtsOfContours [2, 2].
    let mut ttf = FONT_SHELL.to_vec();
    let count = u16::from_be_bytes(ttf[4..6].try_into().unwrap());
    let head_rec = (0..usize::from(count))
        .map(|i| 12 + i * 16)
        .find(|&at| &ttf[at..at + 4] == b"head")
        .expect("head table");
    let head = u32::from_be_bytes(ttf[head_rec + 8..head_rec + 12].try_into().unwrap()) as usize;
    ttf[head + 50..head + 52].copy_from_slice(&1u16.to_be_bytes()); // long loca
    let mut bad_glyph = 2i16.to_be_bytes().to_vec();
    for coord in [0i16, 0, 200, 200] {
        bad_glyph.extend_from_slice(&coord.to_be_bytes());
    }
    bad_glyph.extend_from_slice(&2u16.to_be_bytes());
    bad_glyph.extend_from_slice(&2u16.to_be_bytes()); // corrupt duplicate contour end
    bad_glyph.extend_from_slice(&0u16.to_be_bytes());
    bad_glyph.extend_from_slice(&[1, 1, 1]);
    for delta in [0i16, 100, 100, 0, 200, -200] {
        bad_glyph.extend_from_slice(&delta.to_be_bytes());
    }
    let mut loca = 0u32.to_be_bytes().to_vec();
    let end = u32::try_from(bad_glyph.len()).unwrap();
    for _ in 0..4 {
        loca.extend_from_slice(&end.to_be_bytes());
    }
    replace_sfnt_table(&mut ttf, b"glyf", &bad_glyph);
    replace_sfnt_table(&mut ttf, b"loca", &loca);
    let bad_ttf = Font::parse(ttf).unwrap();
    assert_eq!(bad_ttf.glyph_outline(0), Err(OutlineError::Malformed));

    // Negative control 2 (CFF1): replace rmoveto (21) with rlineto (5) in glyph 3.
    let mut bad_otf = CID.to_vec();
    let program = [28, 0, 0, 28, 0, 0, 21, 28, 255, 150, 10, 14];
    let at = bad_otf
        .windows(program.len())
        .position(|w| w == program)
        .expect("glyph 3 charstring pattern");
    bad_otf[at + 6] = 5;
    let bad_cff = Font::parse(bad_otf).unwrap();
    let err = bad_cff.cff_outline(3).unwrap_err();
    assert_eq!(err.kind, SubsetErrorKind::Malformed);
    assert_eq!(err.table, *b"CFF ");
    assert_eq!(err.glyph, Some(3));
}
