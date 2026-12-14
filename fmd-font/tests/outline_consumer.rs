//! UCR-12a. Reproduce with cargo test -p fmd-font --test outline_consumer.
//! No bundled-faces feature, platform font discovery or shaping requirement.
//!
//! Independent vectors from FontTools 4.61.1: draw each cmap glyph from
//! TTFont(path).getGlyphSet() into a RecordingPen and replay each closed
//! contour into a fresh AreaPen. All coordinates below are y-up design units.
#![allow(clippy::unwrap_used)]

use fmd_font::Font;
use fmd_font::cff::Command;
use fmd_font::outline::{Contour, Point, Segment};

const PLEX: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const CID: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat3.otf");

fn signed_area(contour: &Contour) -> f64 {
    // Green's theorem for lines and quadratic Bézier segments.
    let cross = |a: Point, b: Point| a.x * b.y - a.y * b.x;
    let mut area = 0.0;
    let mut from = contour.start;
    for &segment in &contour.segments {
        area += match segment {
            Segment::Line { to } => cross(from, to) / 2.0,
            Segment::Quad { ctrl, to } => {
                (cross(from, to) + 2.0 * (cross(from, ctrl) + cross(ctrl, to))) / 6.0
            }
        };
        from = segment.to();
    }
    assert_eq!(from, contour.start);
    area
}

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
    assert!((signed_area(outer) + 202875.5416666667).abs() < 1e-7);
    assert!((signed_area(inner) - 99917.33333333334).abs() < 1e-7);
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
    // implicit right-to-left closing edge. FontTools signed area is -24000.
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
    assert_eq!(font.cff_glyph_bbox(gid).unwrap(), Some([0, 0, 200, 150]));
}
