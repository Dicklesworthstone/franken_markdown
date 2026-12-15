//! Place already-shaped display items into device space without re-shaping.
use super::DisplayTextRun;
use crate::text::{
    Font, FontId,
    raster::{GlyphMask, MaskRasterizer, RasterError, RasterOptions},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayRasterError {
    Unshaped,
    MissingBaseline,
    InvalidLayout,
    Raster(RasterError),
}
impl core::fmt::Display for DisplayRasterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "display text rasterization failed: {self:?}")
    }
}
impl std::error::Error for DisplayRasterError {}

impl DisplayTextRun {
    /// Paint this display item's retained glyphs in its original visual order.
    /// `options.origin` translates the document's (0,0) in device pixels.
    /// Use the composed baseline whenever supplied. For legacy lines a host
    /// must supply the absolute baseline in layout units. Never infer it
    /// from the bottom of a line containing mixed faces or inline objects.
    pub fn rasterize<'a>(
        &self,
        mut options: RasterOptions,
        legacy_baseline: Option<f32>,
        face_for: impl FnMut(FontId) -> Option<&'a Font>,
        backend: &mut (impl MaskRasterizer + ?Sized),
    ) -> Result<Vec<GlyphMask>, DisplayRasterError> {
        let run = self.font_run.as_ref().ok_or(DisplayRasterError::Unshaped)?;
        let baseline = self
            .baseline_y
            .or(legacy_baseline)
            .ok_or(DisplayRasterError::MissingBaseline)?;
        if !self.has_valid_placement()
            || !self.bounds.x.is_finite()
            || !self.bounds.y.is_finite()
            || !self.bounds.right().is_finite()
            || !self.bounds.bottom().is_finite()
            || self.bounds.height <= 0.0
            || self.bounds.width < 0.0
            || !baseline.is_finite()
            || baseline < self.bounds.y
            || baseline > self.bounds.bottom()
            || run.logical_text != self.text
            || run.context.font_size != self.font_size
        {
            return Err(DisplayRasterError::InvalidLayout);
        }
        options.origin[0] += f64::from(self.bounds.x) * options.scale;
        options.origin[1] += f64::from(baseline) * options.scale;
        run.rasterize(options, face_for, backend)
            .map_err(DisplayRasterError::Raster)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::display::DisplayRect;
    use crate::span::SourceSpan;
    use crate::text::raster::{Grayscale, MaskBounds};
    use crate::text::{Direction, FontOrigin, OwnedTextRun, TextRunContext, shaping::ShapeOptions};

    fn label(face: &Font) -> DisplayTextRun {
        let options = ShapeOptions {
            script: *b"arab",
            direction: Direction::RightToLeft,
            ..Default::default()
        };
        let shaped = face.shape("بَب", &options).unwrap();
        let run = OwnedTextRun::from_shaped_run(
            TextRunContext {
                font_id: FontId(11),
                font_size: 10.0,
                script: options.script,
                language: options.language,
                direction: options.direction,
                font_origin: FontOrigin::BundledFace,
            },
            &shaped,
            10.0 / f32::from(face.units_per_em),
        )
        .unwrap();
        DisplayTextRun {
            bounds: DisplayRect::new(8.0, 12.0, run.total_advance, 16.0),
            text: run.logical_text.clone(),
            font_run: Some(run),
            color_role: "text".into(),
            fill: None,
            source_span: SourceSpan::new(0, "بَب".len()),
            font_size: 10.0,
            baseline_y: Some(24.0),
            math_fallback: None,
        }
    }

    #[test]
    fn cell_crop_matches_page_at_fractional_scale_with_mark_and_row_padding() {
        let face = Font::parse_static(include_bytes!(
            "../../fmd-font/fonts/test-shaping/FmdShaping.ttf"
        ))
        .unwrap();
        let text = label(&face);
        let mut backend = Grayscale::default();
        let resolver = |id| (id == FontId(11)).then_some(&face);
        let opts = RasterOptions {
            origin: [0.25, 0.5],
            scale: 1.5,
            ..Default::default()
        };
        let page = text
            .rasterize(opts, Some(20.0), resolver, &mut backend)
            .unwrap();
        assert_eq!(page.len(), 3);
        assert_eq!(page[0].placement.origin, [12.25, 36.5]);
        assert_eq!(page[1].placement.origin[1], 29.0);
        let mut pixels = vec![0u8; 48 * 48];
        let bounds = MaskBounds {
            left: 0,
            top: 0,
            width: 48,
            height: 48,
        };
        for mask in &page {
            mask.composite_over(bounds, 48, &mut pixels).unwrap();
        }
        // A cell client uses the original run with a local baseline. Crop
        // inside the first and last glyphs and through the top of the mark.
        let tile = MaskBounds {
            left: 14,
            top: 25,
            width: 8,
            height: 12,
        };
        let run = text.font_run.as_ref().unwrap();
        let cell = run
            .rasterize(
                RasterOptions {
                    origin: [12.25, 36.5],
                    ..opts
                },
                resolver,
                &mut backend,
            )
            .unwrap();
        let mut rows = vec![0u8; tile.height * 11];
        for mask in &cell {
            mask.composite_over(tile, 11, &mut rows).unwrap();
        }
        assert!(rows.iter().any(|&v| v != 0));
        for (r, row) in rows.as_chunks::<11>().0.iter().enumerate() {
            let start = (25 + r) * 48 + 14;
            assert_eq!(&row[..8], &pixels[start..start + 8]);
            assert_eq!(&row[8..], &[0; 3]);
        }
        let before = rows.clone();
        assert_eq!(
            cell[0].composite_over(tile, usize::MAX, &mut rows),
            Err(RasterError::MaskLimit)
        );
        assert_eq!(rows, before);
        let mut half = cell[0].clone();
        half.placement.bounds = MaskBounds {
            width: 1,
            height: 1,
            ..tile
        };
        half.coverage = vec![128];
        rows[0] = 128;
        half.composite_over(tile, 11, &mut rows).unwrap();
        assert_eq!(rows[0], 192);
    }

    #[test]
    fn legacy_baseline_and_shaping_must_belong_to_the_display_snapshot() {
        let face = Font::parse_static(include_bytes!(
            "../../fmd-font/fonts/test-shaping/FmdShaping.ttf"
        ))
        .unwrap();
        let mut text = label(&face);
        let paint = |text: &DisplayTextRun, baseline| {
            text.rasterize(
                Default::default(),
                baseline,
                |_| Some(&face),
                &mut Grayscale::default(),
            )
        };
        let original = paint(&text, None).unwrap();
        text.baseline_y = None;
        assert_eq!(paint(&text, None), Err(DisplayRasterError::MissingBaseline));
        assert_eq!(paint(&text, Some(24.0)).unwrap(), original);
        assert_eq!(
            paint(&text, Some(f32::NAN)),
            Err(DisplayRasterError::InvalidLayout)
        );
        text.text.push('x');
        assert_eq!(
            paint(&text, Some(24.0)),
            Err(DisplayRasterError::InvalidLayout)
        );
        text.font_run = None;
        assert_eq!(paint(&text, Some(24.0)), Err(DisplayRasterError::Unshaped));
    }
}
