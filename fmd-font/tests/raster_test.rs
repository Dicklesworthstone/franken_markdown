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

/// The oracle bitmap is independently rendered by FreeType at integer pen
/// origin with grid fitting off. Compare in absolute device space so that
/// shifting a mask by one pixel or cropping a counter cannot pass by matching
/// only dimensions, advances or aggregate darkness.
#[test]
fn grayscale_tracks_unhinted_freetype_for_quadratic_composite_cubic_and_mark() {
    use fmd_font::{
        PlatformRunGlyph, PlatformShapedOutput, ShapingRouteKind, assemble_platform_run,
    };
    let mut backend = Grayscale::default();
    let mut checked = 0;
    for row in include_str!("grayscale_reference.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let cells: Vec<_> = row.split('\t').collect();
        let num = |i: usize| cells[i].parse::<i32>().unwrap();
        let (data, ch) = match (cells[0], num(1)) {
            ("plex", 47) => (PLEX, 'O'),
            ("plex", 255) => (PLEX, 'é'),
            ("cff", 3) => (CID, '日'),
            ("mark", 7) => (SIMPLE, '\u{301}'),
            _ => panic!("unexpected sample"),
        };
        let face = Font::parse_static(data).unwrap();
        let gid = face.glyph_index(ch);
        assert_eq!(i32::from(gid), num(1));
        if ch == 'é' {
            assert!(face.is_composite(gid));
        }
        let size = num(2) as f32;
        let advance = f32::from(face.advance_width(gid)) * size / f32::from(face.units_per_em);
        let id = FontId::from_font_data(data);
        let context = TextRunContext {
            font_id: id,
            font_size: size,
            script: *b"latn",
            language: *b"dflt",
            direction: Direction::LeftToRight,
            font_origin: FontOrigin::BundledFace,
        };
        let glyph = PlatformRunGlyph {
            glyph_id: gid,
            font_id: id,
            cluster_byte_offset: 0,
            cluster_byte_len: ch.len_utf8(),
            x_advance: advance,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        };
        let run = assemble_platform_run(
            context,
            PlatformShapedOutput {
                logical_text: ch.to_string(),
                direction: Direction::LeftToRight,
                font_size: size,
                glyphs: vec![glyph],
                fallback_faces: vec![],
                route_kind: ShapingRouteKind::SimulatedPlatform,
            },
        )
        .unwrap();
        let masks = run
            .rasterize(Default::default(), |_| Some(&face), &mut backend)
            .unwrap();
        let actual = &masks[0];
        assert!((actual.placement.advance[0] * 64.0 - f64::from(num(3))).abs() <= 1.0);
        let b = actual.placement.bounds;
        let (left, top, w, h) = (num(4), -num(5), num(6), num(7));
        if cells[0] == "cff" {
            // The clockwise cubic has exact signed area -24,000 at 1000 upem.
            // At 9px, direct FreeType emits 444/255 square pixels, versus
            // 1.944 analytically. Use both the low-resolution sample's maximum
            // local error and the box-filtered sample's absolute coverage.
            let ink = actual.coverage.iter().map(|&v| f64::from(v)).sum::<f64>() / 255.0;
            assert!(
                (ink - 0.024 * f64::from(size).powi(2)).abs() < 0.2,
                "{size} {ink}"
            );
        }
        for (reference, supersampled) in [(cells[8], false), (cells[9], true)] {
            let expected: Vec<u8> = (0..reference.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&reference[i..i + 2], 16).unwrap())
                .collect();
            assert_eq!(expected.len(), (w * h) as usize);
            let mut total = 0u64;
            let mut worst = 0u8;
            for y in top.min(b.top)..(top + h).max(b.top + b.height as i32) {
                for x in left.min(b.left)..(left + w).max(b.left + b.width as i32) {
                    let pixel = |pixels: &[u8], x0: i32, y0: i32, width: i32, height: i32| {
                        if (0..width).contains(&(x - x0)) && (0..height).contains(&(y - y0)) {
                            pixels[((y - y0) * width + x - x0) as usize]
                        } else {
                            0
                        }
                    };
                    let delta = pixel(&expected, left, top, w, h).abs_diff(pixel(
                        &actual.coverage,
                        b.left,
                        b.top,
                        b.width as i32,
                        b.height as i32,
                    ));
                    total += u64::from(delta);
                    worst = worst.max(delta);
                }
            }
            let mean = total as f64 / f64::from(w * h);
            eprintln!("{ch} at {size}px, supersampled={supersampled}, mean {mean:.3}, max {worst}");
            assert!(
                if supersampled {
                    mean < 3.0 && worst <= 12
                } else {
                    worst <= 28
                },
                "{ch} {size}px mean {mean} peak {worst}"
            );
        }
        checked += 1;
    }
    assert_eq!(checked, 12);
}

#[test]
fn same_rtl_run_in_cell_and_document_preserves_cluster_offsets_and_masks() {
    let face = Font::parse_static(SIMPLE).unwrap();
    let run = shape(&face, "بَب", 9.0, true);
    let mut backend = Grayscale::default();
    let mut render = |origin| {
        run.rasterize(
            RasterOptions {
                origin,
                ..Default::default()
            },
            |_| Some(&face),
            &mut backend,
        )
        .unwrap()
    };
    let cell = render([0.25, 9.5]);
    let document = render([173.25, 214.5]);
    assert_eq!(cell.len(), 3);
    for (i, (a, b)) in cell.iter().zip(&document).enumerate() {
        assert_eq!(a.coverage, b.coverage);
        assert!(a.coverage.iter().any(|&x| x > 0));
        assert_eq!(b.placement.bounds.left - a.placement.bounds.left, 173);
        assert_eq!(b.placement.bounds.top - a.placement.bounds.top, 205);
        assert_eq!(a.placement.cluster_index, run.glyphs[i].cluster_index);
    }
    assert_eq!(cell[1].placement.advance[0], 0.0);
    assert!(cell[1].placement.origin[1] < cell[2].placement.origin[1]);
    // A refusal after the first glyph cannot leak partial output.
    let limit = cell[0].coverage.len();
    assert_eq!(
        run.rasterize(
            RasterOptions {
                max_bytes: limit,
                ..Default::default()
            },
            |_| Some(&face),
            &mut backend
        ),
        Err(RasterError::MaskLimit)
    );
}

#[test]
fn malformed_glyph_fails_before_the_backend_sees_it() {
    let mut data = PLEX.to_vec();
    // Two identical contour ends in the bundled lowercase o.
    let ends = &mut data[14306..14310];
    assert_eq!(ends, [0, 19, 0, 33]);
    ends[1] = 33;
    let bad = Font::parse(data).unwrap();
    let mut run = shape(&Font::parse_static(SIMPLE).unwrap(), "a", 12.0, false);
    run.glyphs[0].glyph_id = bad.glyph_index('o');
    let mut backend = Consumer::default();
    assert_eq!(
        run.rasterize(Default::default(), |_| Some(&bad), &mut backend),
        Err(RasterError::Quadratic(
            fmd_font::outline::OutlineError::Malformed
        ))
    );
    assert_eq!(backend.calls, 0);
}

#[test]
fn mixed_line_masks_share_logical_cluster_ids_and_one_allocation_budget() {
    use fmd_font::text_run::bidi::BidiLine;
    let face = Font::parse_static(SIMPLE).unwrap();
    let line = BidiLine::shape(
        &face,
        "a\u{301}بَبfi",
        Direction::RightToLeft,
        FontId(42),
        FontOrigin::BundledFace,
        10.0,
    )
    .unwrap();
    let mut backend = Grayscale::default();
    let opts = RasterOptions {
        origin: [2.5, 15.0],
        scale: 2.0,
        ..Default::default()
    };
    let mut commands = 0;
    line.visit_outlines(
        opts,
        |_| Some(&face),
        |g| {
            commands += g.commands.len();
            Ok(())
        },
    )
    .unwrap();
    let mut render = |o| line.rasterize(o, |id| (id == FontId(42)).then_some(&face), &mut backend);
    let masks = render(opts).unwrap();
    assert_eq!(
        masks
            .iter()
            .map(|g| g.placement.cluster_index)
            .collect::<Vec<_>>(),
        [3, 2, 1, 1, 0, 0]
    );
    assert_eq!(
        masks
            .iter()
            .map(|g| g.placement.glyph_id)
            .collect::<Vec<_>>(),
        [6, 14, 21, 12, 2, 7]
    );
    assert_eq!(masks[0].placement.origin, [2.5, 15.0]);
    assert_eq!(masks[1].placement.origin, [12.5, 15.0]);
    assert_eq!(masks[2].placement.origin, [25.5, 5.0]);
    assert_eq!(masks[4].placement.origin, [32.5, 15.0]);
    let bytes = masks.iter().map(|m| m.coverage.len()).sum::<usize>();
    assert_eq!(
        render(RasterOptions {
            max_bytes: bytes - 1,
            ..opts
        }),
        Err(RasterError::MaskLimit)
    );
    assert_eq!(
        render(RasterOptions {
            max_commands: commands - 1,
            ..opts
        }),
        Err(RasterError::CommandLimit)
    );
    assert_eq!(
        render(RasterOptions {
            max_commands: commands,
            max_bytes: bytes,
            ..opts
        })
        .unwrap(),
        masks
    );
}
