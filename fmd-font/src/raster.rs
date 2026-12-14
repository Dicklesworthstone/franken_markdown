//! Device-space paths and bounded, caller-selected grayscale masks for shaped text.
//!
//! The layout pen, clusters and offsets come from the original run. Outlines
//! supply ink and bearings only. Coordinates here are in pixels, x right, y down.
//! A font resolver must return the exact face used for each glyph, including
//! fallback glyphs. No host font lookup or implicit substitution takes place.

use crate::text_run::bidi::BidiLine;
use crate::{Font, FontId, OwnedTextRun, SubsetError, cff, outline};
use core::fmt;

mod grayscale;
pub use grayscale::Grayscale;

/// Hard ceilings apply even when the caller supplies a larger allowance.
pub const MAX_GLYPHS: usize = 4096;
pub const MAX_COMMANDS: usize = 262_144;
pub const MAX_MASK_DIMENSION: usize = 2048;
pub const MAX_RUN_BYTES: usize = 16 * 1024 * 1024;
const MAX_COORD: f64 = 16_777_216.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hinting {
    #[default]
    Unhinted,
    /// Round the shared baseline and round face ascent/descent outwards.
    /// Preserve fractional glyph advances, offsets and contour coordinates.
    SnapVerticalMetrics,
    /// Explicitly refused. This decoder never executes font bytecode.
    TrueTypeBytecode,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterOptions {
    /// Device coordinates of the run's left edge and baseline.
    pub origin: [f64; 2],
    /// Pixels per layout unit, e.g. 96/72 for point-based text at 96 dpi.
    pub scale: f64,
    pub hinting: Hinting,
    /// Aggregate coverage bytes for all glyphs, including transparent pixels.
    pub max_bytes: usize,
    /// Aggregate path commands, including moves and closes.
    pub max_commands: usize,
}
impl Default for RasterOptions {
    fn default() -> Self {
        Self {
            origin: [0.0; 2],
            scale: 1.0,
            hinting: Hinting::Unhinted,
            max_bytes: MAX_RUN_BYTES,
            max_commands: MAX_COMMANDS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterError {
    InvalidPlacement,
    UnsupportedHinting,
    MissingFace(FontId),
    MissingGlyph(FontId, u16),
    Quadratic(outline::OutlineError),
    Cubic(SubsetError),
    GlyphLimit,
    CommandLimit,
    MaskLimit,
    WorkLimit,
    Backend,
}
impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "glyph rasterization failed: {self:?}")
    }
}
impl std::error::Error for RasterError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
}

/// Absolute, pixel-aligned allocation including all control points. The
/// coverage can be smaller than this conservative rectangle. Empty glyphs
/// have zero area and still contribute their original advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskBounds {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
}

/// Both shaped advances and unshaped face metrics are exposed in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub font_id: FontId,
    pub glyph_id: u16,
    pub cluster_index: usize,
    /// Positioned glyph origin, including mark and baseline offsets.
    pub origin: [f64; 2],
    pub advance: [f64; 2],
    pub pixels_per_unit: f64,
    pub left_side_bearing: f64,
    pub right_side_bearing: f64,
    /// Baseline-relative y-down face ascender and descender coordinates.
    pub vertical_extents: [f64; 2],
    pub bounds: MaskBounds,
}

/// Absolute device-space commands. Subtract bounds.left/top to address a mask.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCommand {
    Move([f64; 2]),
    Line([f64; 2]),
    Quad([f64; 2], [f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    Close,
}
#[derive(Debug)]
pub struct DeviceOutline<'a> {
    pub placement: Placement,
    pub fill_rule: FillRule,
    pub commands: &'a [PathCommand],
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlyphMask {
    pub placement: Placement,
    /// Packed rows, stride = bounds.width. Zero is clear, 255 is opaque.
    pub coverage: Vec<u8>,
}

/// One shared allowance per call to [OwnedTextRun::rasterize]. Backends
/// should charge subdivision, scan conversion and other input-dependent work.
pub struct RasterWork(usize);
impl RasterWork {
    pub fn spend(&mut self, units: usize) -> Result<(), RasterError> {
        self.0 = self.0.checked_sub(units).ok_or(RasterError::WorkLimit)?;
        Ok(())
    }
}

/// A trusted consumer supplies the scan converter. It receives a checked,
/// zeroed mask of exactly width * height bytes, only for nonempty bounds.
/// An error aborts the run without returning partial masks.
pub trait MaskRasterizer {
    fn paint(
        &mut self,
        outline: &DeviceOutline<'_>,
        coverage: &mut [u8],
        work: &mut RasterWork,
    ) -> Result<(), RasterError>;
}

fn valid(value: f64) -> Result<f64, RasterError> {
    if value.abs() <= MAX_COORD {
        Ok(value)
    } else {
        Err(RasterError::InvalidPlacement)
    }
}

struct Path<'a> {
    commands: &'a mut Vec<PathCommand>,
    origin: [f64; 2],
    scale: f64,
    min: [f64; 2],
    max: [f64; 2],
}
impl Path<'_> {
    fn point(&mut self, p: outline::Point) -> Result<[f64; 2], RasterError> {
        let xy = [
            valid(self.origin[0] + p.x * self.scale)?,
            valid(self.origin[1] - p.y * self.scale)?,
        ];
        for (axis, v) in xy.iter().enumerate() {
            self.min[axis] = self.min[axis].min(*v);
            self.max[axis] = self.max[axis].max(*v);
        }
        Ok(xy)
    }

    fn decode(
        &mut self,
        face: &Font,
        gid: u16,
        remaining: &mut usize,
        decode_work: &mut usize,
    ) -> Result<[f64; 2], RasterError> {
        use PathCommand::*;
        if face.has_glyf_outlines() {
            let glyph = face
                .glyph_outline_budgeted(gid, decode_work)
                .map_err(RasterError::Quadratic)?;
            for contour in glyph.contours {
                *remaining = remaining
                    .checked_sub(contour.segments.len() + 2)
                    .ok_or(RasterError::CommandLimit)?;
                let start = self.point(contour.start)?;
                self.commands.push(Move(start));
                for segment in contour.segments {
                    let cmd = match segment {
                        outline::Segment::Line { to } => Line(self.point(to)?),
                        outline::Segment::Quad { ctrl, to } => {
                            Quad(self.point(ctrl)?, self.point(to)?)
                        }
                    };
                    self.commands.push(cmd);
                }
                self.commands.push(Close);
            }
            Ok([
                f64::from(glyph.lsb) * self.scale,
                f64::from(glyph.rsb) * self.scale,
            ])
        } else {
            let glyph = face
                .cff_outline_budgeted(gid, decode_work)
                .map_err(RasterError::Cubic)?;
            *remaining = remaining
                .checked_sub(glyph.commands.len())
                .ok_or(RasterError::CommandLimit)?;
            let width = cff::outline_bbox(&glyph)
                .map_err(RasterError::Cubic)?
                .map_or(0.0, |[x0, _, x1, _]| {
                    (f64::from(x1) - f64::from(x0)) * self.scale
                });
            for command in glyph.commands {
                let cmd = match command {
                    cff::Command::Move(p) => Move(self.point(p)?),
                    cff::Command::Line(p) => Line(self.point(p)?),
                    cff::Command::Curve(a, b, p) => {
                        Cubic(self.point(a)?, self.point(b)?, self.point(p)?)
                    }
                    cff::Command::Close => Close,
                };
                self.commands.push(cmd);
            }
            let left = f64::from(glyph.lsb) * self.scale;
            Ok([left, f64::from(glyph.advance) * self.scale - left - width])
        }
    }

    fn bounds(&self) -> Result<MaskBounds, RasterError> {
        if self.commands.is_empty() {
            return Ok(MaskBounds {
                left: self.origin[0].floor() as i32,
                top: self.origin[1].floor() as i32,
                width: 0,
                height: 0,
            });
        }
        let [left, top] = self.min.map(f64::floor);
        let width = (self.max[0].ceil() - left) as usize;
        let height = (self.max[1].ceil() - top) as usize;
        if width > MAX_MASK_DIMENSION || height > MAX_MASK_DIMENSION {
            return Err(RasterError::MaskLimit);
        }
        Ok(MaskBounds {
            left: left as i32,
            top: top as i32,
            width,
            height,
        })
    }
}

impl OwnedTextRun {
    /// Visit borrowed paths one glyph at a time, without allocating masks.
    /// Earlier visits stand if a later glyph fails. For all-or-nothing
    /// coverage publication use [Self::rasterize].
    pub fn visit_outlines<'a>(
        &self,
        options: RasterOptions,
        face_for: impl FnMut(FontId) -> Option<&'a Font>,
        visit: impl FnMut(&DeviceOutline<'_>) -> Result<(), RasterError>,
    ) -> Result<(), RasterError> {
        visit_runs([(self, 0.0, 0)], options, face_for, visit)
    }

    /// Rasterize in glyph array order, retaining blank glyphs and source
    /// cluster identity. No masks are published on failure.
    pub fn rasterize<'a>(
        &self,
        options: RasterOptions,
        face_for: impl FnMut(FontId) -> Option<&'a Font>,
        backend: &mut (impl MaskRasterizer + ?Sized),
    ) -> Result<Vec<GlyphMask>, RasterError> {
        paint_runs([(self, 0.0, 0)], options, face_for, backend)
    }
}

impl BidiLine {
    /// Visit the entire line in visual order with line-relative logical cluster IDs.
    /// Earlier visits stand if a later glyph fails. For all-or-nothing
    /// coverage publication use [Self::rasterize].
    pub fn visit_outlines<'a>(
        &self,
        options: RasterOptions,
        face_for: impl FnMut(FontId) -> Option<&'a Font>,
        visit: impl FnMut(&DeviceOutline<'_>) -> Result<(), RasterError>,
    ) -> Result<(), RasterError> {
        visit_runs(
            self.visual_runs()
                .iter()
                .map(|r| (&r.run, r.origin_x, r.first_cluster)),
            options,
            face_for,
            visit,
        )
    }

    /// Rasterize in visual order with shared budgets across all runs, retaining logical
    /// cluster identity. No masks are published on failure.
    pub fn rasterize<'a>(
        &self,
        options: RasterOptions,
        face_for: impl FnMut(FontId) -> Option<&'a Font>,
        backend: &mut (impl MaskRasterizer + ?Sized),
    ) -> Result<Vec<GlyphMask>, RasterError> {
        paint_runs(
            self.visual_runs()
                .iter()
                .map(|r| (&r.run, r.origin_x, r.first_cluster)),
            options,
            face_for,
            backend,
        )
    }
}

fn visit_runs<'a, 'run>(
    runs: impl IntoIterator<Item = (&'run OwnedTextRun, f32, usize)>,
    options: RasterOptions,
    mut face_for: impl FnMut(FontId) -> Option<&'a Font>,
    mut visit: impl FnMut(&DeviceOutline<'_>) -> Result<(), RasterError>,
) -> Result<(), RasterError> {
    if options.hinting == Hinting::TrueTypeBytecode {
        return Err(RasterError::UnsupportedHinting);
    }
    let scale = options.scale;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(RasterError::InvalidPlacement);
    }
    let [x, baseline] = options.origin;
    valid(x)?;
    valid(baseline)?;
    let snap = options.hinting == Hinting::SnapVerticalMetrics;
    let baseline = if snap { baseline.round() } else { baseline };
    let mut commands = Vec::new();
    let mut remaining = options.max_commands.min(MAX_COMMANDS);
    let mut bytes = options.max_bytes.min(MAX_RUN_BYTES);
    let mut glyphs = MAX_GLYPHS;
    let mut decode_work = 4_194_304;
    for (run, x_offset, first_cluster) in runs {
        glyphs = glyphs
            .checked_sub(run.glyphs.len())
            .ok_or(RasterError::GlyphLimit)?;
        let left = valid(x + f64::from(x_offset) * scale)?;
        let ppem = f64::from(run.context.font_size) * scale;
        if !(ppem > 0.0 && ppem <= MAX_COORD) {
            return Err(RasterError::InvalidPlacement);
        }
        let mut pen = [0.0, 0.0];
        let mut cluster_end = 0;

        for (i, g) in run.glyphs.iter().enumerate() {
            let cluster = run
                .clusters
                .get(g.cluster_index)
                .ok_or(RasterError::InvalidPlacement)?;
            if !cluster.glyph_range.contains(&i)
                || cluster.glyph_range.end > run.glyphs.len()
                || g.x_advance < 0.0
                || !cluster.x_end.is_finite()
                || cluster.x_end < cluster.x_start
                || cluster.cluster_index != g.cluster_index
            {
                return Err(RasterError::InvalidPlacement);
            }
            // Cluster positions are authoritative, including host-positioned
            // RTL clusters. Only advance between glyphs of the same cluster.
            if i == cluster_end {
                if cluster.glyph_range.start != i {
                    return Err(RasterError::InvalidPlacement);
                }
                cluster_end = cluster.glyph_range.end;
                pen[0] = valid(left + f64::from(cluster.x_start) * scale)?;
            } else if cluster.glyph_range.end != cluster_end
                || run.glyphs[i - 1].cluster_index != g.cluster_index
            {
                return Err(RasterError::InvalidPlacement);
            }
            let origin = [
                valid(pen[0] + f64::from(g.x_offset) * scale)?,
                valid(baseline + pen[1] - f64::from(g.y_offset) * scale)?,
            ];
            let advance = [
                valid(f64::from(g.x_advance) * scale)?,
                valid(-f64::from(g.y_advance) * scale)?,
            ];
            pen[0] = valid(pen[0] + advance[0])?;
            pen[1] = valid(pen[1] + advance[1])?;
            let face = face_for(g.font_id).ok_or(RasterError::MissingFace(g.font_id))?;
            if g.glyph_id == 0 || g.glyph_id >= face.num_glyphs {
                return Err(RasterError::MissingGlyph(g.font_id, g.glyph_id));
            }
            if face.units_per_em == 0 {
                return Err(RasterError::InvalidPlacement);
            }
            let pixels_per_unit = ppem / f64::from(face.units_per_em);
            let top = -f64::from(face.ascent) * pixels_per_unit;
            let bottom = -f64::from(face.descent) * pixels_per_unit;
            commands.clear();
            let mut path = Path {
                commands: &mut commands,
                origin,
                scale: pixels_per_unit,
                min: [f64::INFINITY; 2],
                max: [f64::NEG_INFINITY; 2],
            };
            let [left_side_bearing, right_side_bearing] =
                path.decode(face, g.glyph_id, &mut remaining, &mut decode_work)?;
            let bounds = path.bounds()?;
            bytes = bytes
                .checked_sub(bounds.width * bounds.height)
                .ok_or(RasterError::MaskLimit)?;
            let placement = Placement {
                glyph_id: g.glyph_id,
                font_id: g.font_id,
                cluster_index: first_cluster + g.cluster_index,
                origin,
                advance,
                pixels_per_unit,
                left_side_bearing,
                right_side_bearing,
                vertical_extents: if snap {
                    [top.floor(), bottom.ceil()]
                } else {
                    [top, bottom]
                },
                bounds,
            };
            visit(&DeviceOutline {
                placement,
                fill_rule: FillRule::NonZero,
                commands: &commands,
            })?;
        }
    }
    Ok(())
}
fn paint_runs<'a, 'run>(
    runs: impl IntoIterator<Item = (&'run OwnedTextRun, f32, usize)>,
    options: RasterOptions,
    face_for: impl FnMut(FontId) -> Option<&'a Font>,
    backend: &mut (impl MaskRasterizer + ?Sized),
) -> Result<Vec<GlyphMask>, RasterError> {
    let mut masks = Vec::new();
    let mut work = RasterWork(128 * 1024 * 1024);
    visit_runs(runs, options, face_for, |outline| {
        let placement = outline.placement;
        let bounds = placement.bounds;
        let len = bounds.width * bounds.height;
        let mut coverage = Vec::new();
        coverage
            .try_reserve_exact(len)
            .map_err(|_| RasterError::MaskLimit)?;
        coverage.resize(len, 0);
        if len != 0 {
            backend.paint(outline, &mut coverage, &mut work)?;
        }
        masks.push(GlyphMask {
            placement,
            coverage,
        });
        Ok(())
    })?;
    Ok(masks)
}

impl GlyphMask {
    /// Composite into a caller-owned gray8 alpha plane using source-over.
    /// The plane may be a cell, page or tile with an arbitrary device origin.
    /// Bytes past the visible width in each row are untouched. Invalid sizes
    /// fail before writing, and a fully clipped glyph is a no-op.
    pub fn composite_over(
        &self,
        tile: MaskBounds,
        stride: usize,
        pixels: &mut [u8],
    ) -> Result<(), RasterError> {
        let src = self.placement.bounds;
        if tile.width > stride
            || stride
                .checked_mul(tile.height)
                .is_none_or(|n| n > pixels.len())
            || src.width > MAX_MASK_DIMENSION
            || src.height > MAX_MASK_DIMENSION
            || src.width * src.height != self.coverage.len()
        {
            return Err(RasterError::MaskLimit);
        }
        // Opposite ends of the i32 coordinate space can differ by u32::MAX.
        let clip = |from: i32, to: i32, src_len: usize, dst_len: usize| {
            let delta = i64::from(from) - i64::from(to);
            let skip_src = (-delta).max(0) as usize;
            let skip_dst = delta.max(0) as usize;
            let len = src_len
                .saturating_sub(skip_src)
                .min(dst_len.saturating_sub(skip_dst));
            (skip_src, skip_dst, len)
        };
        let (sx, dx, w) = clip(src.left, tile.left, src.width, tile.width);
        let (sy, dy, h) = clip(src.top, tile.top, src.height, tile.height);
        if w == 0 || h == 0 {
            return Ok(());
        }
        for r in 0..h {
            let from = (sy + r) * src.width + sx;
            let to = (dy + r) * stride + dx;
            for (&a, b) in self.coverage[from..from + w]
                .iter()
                .zip(&mut pixels[to..to + w])
            {
                let alpha = u16::from(a);
                *b = (alpha + ((255 - alpha) * u16::from(*b) + 127) / 255) as u8;
            }
        }
        Ok(())
    }
}
