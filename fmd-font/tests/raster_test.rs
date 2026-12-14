//! Consumer tests exercise conversion from the original shaped run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_font::raster::*;
use fmd_font::shaping::{Direction, ShapeOptions};
use fmd_font::{Font, FontId, FontOrigin, OwnedTextRun, TextRunContext};

const SIMPLE: &[u8] = include_bytes!("../fonts/test-shaping/FmdShaping.ttf");
const PLEX: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const CID: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat0.otf");

fn shape(font: &Font, text: &str, size: f32, rtl: bool) -> OwnedTextRun {
    let opts = if rtl {
        ShapeOptions {
            direction: Direction::RightToLeft,
            script: *b"arab",
            ..Default::default()
        }
    } else {
        ShapeOptions::default()
    };
    let shaped = font.shape(text, &opts).unwrap();
    OwnedTextRun::from_shaped_run(
        TextRunContext {
            font_id: FontId(1),
            font_size: size,
            script: opts.script,
            language: opts.language,
            direction: opts.direction,
            font_origin: FontOrigin::BundledFace,
        },
        &shaped,
        size / f32::from(font.units_per_em),
    )
    .unwrap()
}

#[test]
fn shaped_origins_keep_marks_clusters_and_visual_order() {
    let face = Font::parse_static(SIMPLE).unwrap();
    let run = shape(&face, "a\u{301}b", 20.0, false);
    let options = RasterOptions {
        origin: [-2.25, 20.375],
        scale: 1.5,
        ..Default::default()
    };
    let mut positions = Vec::new();
    run.visit_outlines(
        options,
        |_| Some(&face),
        |g| {
            assert_eq!(g.fill_rule, FillRule::NonZero);
            positions.push(g.placement);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(positions.len(), 3);
    assert_eq!(positions[0].origin, [-2.25, 20.375]);
    // HarfBuzz reference: advance 500 then mark offset (-350,+500), 1000 upem.
    assert_eq!(positions[1].origin, [2.25, 5.375]);
    assert_eq!(positions[1].advance, [0.0, 0.0]);
    assert_eq!(positions[1].cluster_index, 0);
    assert_eq!(positions[2].origin, [12.75, 20.375]);
    let rtl = shape(&face, "باب", 20.0, true);
    let mut ids = Vec::new();
    rtl.visit_outlines(
        options,
        |_| Some(&face),
        |g| {
            ids.push((
                g.placement.glyph_id,
                g.placement.cluster_index,
                g.placement.origin[0],
            ));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(ids, [(9, 2, -2.25), (18, 1, 12.75), (12, 0, 27.75)]);
}

#[test]
fn fallback_face_selects_cubic_paths_without_changing_pen() {
    let primary = Font::parse_static(PLEX).unwrap();
    let fallback = Font::parse_static(CID).unwrap();
    let shaper = Font::parse_static(SIMPLE).unwrap();
    let mut run = shape(&shaper, "ab", 20.0, false);
    run.glyphs[0].glyph_id = primary.glyph_index('O');
    run.glyphs[1].font_id = FontId(2);
    run.glyphs[1].glyph_id = 3;
    run.clusters[1].font_id = FontId(2);
    let mut paths = Vec::new();
    run.visit_outlines(
        RasterOptions::default(),
        |id| match id.0 {
            1 => Some(&primary),
            2 => Some(&fallback),
            _ => None,
        },
        |g| {
            paths.push((g.placement, g.commands.to_owned()));
            Ok(())
        },
    )
    .unwrap();
    assert!(
        paths[0]
            .1
            .iter()
            .any(|c| matches!(c, PathCommand::Quad(..)))
    );
    let (p, commands) = &paths[1];
    assert_eq!(p.origin, [f64::from(run.clusters[1].x_start), 0.0]);
    assert_eq!(p.advance[0], f64::from(run.glyphs[1].x_advance));
    assert_eq!(p.right_side_bearing, 8.0);
    assert!(commands.contains(&PathCommand::Cubic(
        [p.origin[0], -4.0],
        [p.origin[0] + 4.0, -4.0],
        [p.origin[0] + 4.0, 0.0]
    )));
}

#[derive(Default)]
struct Consumer {
    calls: usize,
}
impl MaskRasterizer for Consumer {
    fn paint(
        &mut self,
        glyph: &DeviceOutline<'_>,
        coverage: &mut [u8],
        work: &mut RasterWork,
    ) -> Result<(), RasterError> {
        let b = glyph.placement.bounds;
        assert_eq!(coverage.len(), b.width * b.height);
        assert!(coverage.iter().all(|&c| c == 0));
        work.spend(coverage.len())?;
        self.calls += 1;
        coverage[0] = 123;
        Ok(())
    }
}

#[test]
fn snapped_baseline_preserves_advance_and_spaces_skip_backend() {
    let face = Font::parse_static(SIMPLE).unwrap();
    let run = shape(&face, "a b", 13.0, false);
    let mut backend = Consumer::default();
    let opts = RasterOptions {
        origin: [0.25, 16.625],
        hinting: Hinting::SnapVerticalMetrics,
        ..Default::default()
    };
    let masks = run.rasterize(opts, |_| Some(&face), &mut backend).unwrap();
    assert_eq!(backend.calls, 2);
    assert_eq!(masks[0].coverage[0], 123);
    assert!(masks[1].coverage.is_empty());
    assert_eq!(masks[0].placement.origin, [0.25, 17.0]);
    assert!(
        masks[0]
            .placement
            .vertical_extents
            .iter()
            .all(|v| v.fract() == 0.0)
    );
    assert_eq!(
        masks[2].placement.origin[0],
        0.25 + f64::from(run.clusters[2].x_start)
    );
}

#[test]
fn refusal_precedes_mask_allocation_or_silent_substitution() {
    let face = Font::parse_static(SIMPLE).unwrap();
    let mut run = shape(&face, "ab", 16.0, false);
    let mut backend = Consumer::default();
    for (opts, error) in [
        (
            RasterOptions {
                hinting: Hinting::TrueTypeBytecode,
                ..Default::default()
            },
            RasterError::UnsupportedHinting,
        ),
        (
            RasterOptions {
                scale: f64::NAN,
                ..Default::default()
            },
            RasterError::InvalidPlacement,
        ),
        (
            RasterOptions {
                scale: 4000.0,
                ..Default::default()
            },
            RasterError::MaskLimit,
        ),
        (
            RasterOptions {
                max_bytes: 0,
                ..Default::default()
            },
            RasterError::MaskLimit,
        ),
        (
            RasterOptions {
                max_commands: 1,
                ..Default::default()
            },
            RasterError::CommandLimit,
        ),
    ] {
        assert_eq!(
            run.rasterize(opts, |_| Some(&face), &mut backend),
            Err(error)
        );
    }
    assert_eq!(
        run.rasterize(Default::default(), |_| None, &mut backend),
        Err(RasterError::MissingFace(FontId(1)))
    );
    run.glyphs[0].glyph_id = 0;
    assert_eq!(
        run.rasterize(Default::default(), |_| Some(&face), &mut backend),
        Err(RasterError::MissingGlyph(FontId(1), 0))
    );
    assert_eq!(backend.calls, 0);
}
