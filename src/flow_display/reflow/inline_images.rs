//! Image atoms in measured inline flow. Public reading text keeps exact alt text;
//! a private composition string gives even empty-alt occurrences a distinct slot.
//! Object slots never reach the host shaper, display text, or caret provenance.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use super::styled::validate_ranges;
use super::{FlowInlineStyle, FlowLayoutError, FlowTextRole, Reflow};
use crate::display::{DisplayImage, DisplayItem, DisplayList, DisplayRect, DisplayTextRun};
use crate::flow_display::inline::FlowInlineImage;
use crate::flow_display::{
    AssetRequestId, AssetResult, FlowInlineRun, ResumableFlowDisplay, UnresolvedAsset,
};
use crate::span::SourceSpan;
use crate::text::OwnedTextRun;

/// All already-admitted occurrences, including pending table continuation rows.
/// Lookup is by occurrence ID; equal destinations never share authorization.
pub(in crate::flow_display) struct Sources<'a> {
    assets: HashMap<AssetRequestId, &'a UnresolvedAsset>,
    resolved: HashMap<AssetRequestId, &'a AssetResult>,
}

impl<'a> Sources<'a> {
    pub(in crate::flow_display) fn new(engine: &'a ResumableFlowDisplay) -> Self {
        let metadata = engine.metadata.iter().chain(
            engine
                .prepared
                .iter()
                .flat_map(|pending| pending.iter().map(|item| &item.meta)),
        );
        Self {
            assets: metadata
                .flat_map(|meta| &meta.publication_assets)
                .map(|asset| (asset.id, asset))
                .collect(),
            resolved: engine
                .resolved_assets
                .iter()
                .filter(|result| result.generation == engine.generation)
                .map(|result| (result.request_id, result))
                .collect(),
        }
    }

    /// Compatibility projection with the same image ownership and size policy.
    /// Ordinary text keeps this API's half-em estimates and absent glyph data.
    /// Parent blocks own reading text and semantic anchors, including image alt.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::flow_display) fn estimate_text(
        &self,
        text: &str,
        images: &[FlowInlineImage],
        x: f32,
        y: f32,
        width: f32,
        size: f32,
        leading: f32,
        color: &str,
        span: SourceSpan,
    ) -> Option<Estimate> {
        if images.is_empty() {
            return None;
        }
        // Prepare before publishing anything. The estimate-only API has no
        // error return; invalid geometry keeps its existing visible alt text.
        let prepared = Composition::new(text, &[], images, self, false, size, width, span).ok()?;
        let mut items = Vec::new();
        let mut line = EstimateLine {
            items: Vec::new(),
            y,
            leading,
            advance: 0.0,
            height: leading,
        };
        for (index, spec) in prepared.runs.iter().enumerate() {
            if let Some(image) = prepared.images.get(&index) {
                let mut image = image.image.clone();
                if line.advance > 0.0 && line.advance + image.bounds.width > width {
                    line.finish(&mut items, false);
                }
                image.bounds.x = x + line.advance;
                line.advance += image.bounds.width;
                line.height = line.height.max(image.bounds.height);
                line.items.push(DisplayItem::Image(image));
            } else {
                // No scalar is removed or sent to a fallback font. As in the
                // legacy estimate path, long physical text is retained whole;
                // only actual newlines and image boundaries produce fragments.
                for physical in prepared.text[spec.range.clone()].split_inclusive('\n') {
                    let hard_break = physical.ends_with('\n');
                    let content = physical.strip_suffix('\n').unwrap_or(physical);
                    if !content.is_empty() {
                        let advance = (content.chars().count() as f32 * size * 0.5).min(width);
                        if line.advance > 0.0 && line.advance + advance > width {
                            line.finish(&mut items, false);
                        }
                        line.items.push(DisplayItem::Text(DisplayTextRun {
                            bounds: DisplayRect::new(x + line.advance, line.y, advance, leading),
                            text: content.to_owned(),
                            font_run: None,
                            color_role: color.to_owned(),
                            fill: None,
                            source_span: span,
                            font_size: size,
                            baseline_y: None,
                            math_fallback: None,
                        }));
                        line.advance += advance;
                    }
                    if hard_break {
                        line.finish(&mut items, true);
                    }
                }
            }
        }
        line.finish(&mut items, false);
        Some(Estimate {
            items,
            height: (line.y - y).max(leading),
        })
    }

    fn prepare(
        &self,
        id: AssetRequestId,
        size: f32,
        width: f32,
        span: SourceSpan,
    ) -> Result<Arc<ImageBox>, FlowLayoutError> {
        let asset = self
            .assets
            .get(&id)
            .ok_or(FlowLayoutError::InvalidShapedRun)?;
        let result = self.resolved.get(&id);
        let natural_width = result.map_or(asset.estimated_width, |value| value.width) as f32;
        let natural_height = result.map_or(asset.estimated_height, |value| value.height) as f32;
        if natural_width <= 0.0 || natural_height <= 0.0 || width <= 0.0 {
            return Err(FlowLayoutError::InvalidShapedRun);
        }
        // Match PDF's inline-image policy in this renderer's logical units.
        // The figure-only paragraph path retains its existing full-size fit.
        let preferred_scale = (1.75 * size / natural_height)
            .min(36.0 * size / natural_width)
            .min(1.0);
        let preferred_width = natural_width * preferred_scale;
        // Multiplying a rounded fit back can exceed the available width by
        // one ULP, which the strict line fit correctly refuses. Keep the exact
        // admitted width and derive the proportional height from that value.
        let image_width = preferred_width.min(width);
        let fit = image_width / preferred_width;
        let image_height = natural_height * preferred_scale * fit;
        if !image_width.is_finite()
            || !image_height.is_finite()
            || image_width <= 0.0
            || image_height <= 0.0
        {
            return Err(FlowLayoutError::InvalidShapedRun);
        }
        Ok(Arc::new(ImageBox {
            image: DisplayImage {
                bounds: DisplayRect::new(0.0, 0.0, image_width, image_height),
                request_id: id.0,
                destination: asset.reference.clone(),
                alt_text: asset.alt_text.clone(),
                is_resolved: result.is_some(),
                source_span: span,
            },
            preferred_width: f64::from(preferred_width),
        }))
    }
}

pub(super) struct ImageBox {
    pub(super) image: DisplayImage,
    pub(super) preferred_width: f64,
}

/// Prepared estimated content is moved into the display list after backgrounds
/// and borders. Preparation never changes paint or hit-test ordering.
pub(in crate::flow_display) struct Estimate {
    items: Vec<DisplayItem>,
    pub(in crate::flow_display) height: f32,
}

impl Estimate {
    pub(in crate::flow_display) fn paint(self, list: &mut DisplayList) {
        for item in self.items {
            list.push_item(item);
        }
    }
}

/// Pending geometry retains the current row; finished items move into Estimate.
/// Text fragment count is bounded by authored newlines and image occurrences,
/// not by scalar count or width.
struct EstimateLine {
    items: Vec<DisplayItem>,
    y: f32,
    leading: f32,
    advance: f32,
    height: f32,
}

impl EstimateLine {
    fn finish(&mut self, output: &mut Vec<DisplayItem>, force: bool) {
        if self.items.is_empty() && !force {
            return;
        }
        for mut item in self.items.drain(..) {
            match &mut item {
                DisplayItem::Text(text) => {
                    text.bounds.y = self.y;
                    text.bounds.height = self.height;
                }
                DisplayItem::Image(image) => {
                    image.bounds.y = self.y + self.height - image.bounds.height;
                }
                _ => {}
            }
            output.push(item);
        }
        self.y += self.height;
        self.advance = 0.0;
        self.height = self.leading;
    }
}

struct Composition {
    text: String,
    runs: Vec<FlowInlineRun>,
    images: HashMap<usize, Arc<ImageBox>>,
}

impl Composition {
    #[allow(clippy::too_many_arguments)]
    fn new(
        text: &str,
        runs: &[FlowInlineRun],
        occurrences: &[FlowInlineImage],
        sources: &Sources<'_>,
        styled: bool,
        size: f32,
        width: f32,
        span: SourceSpan,
    ) -> Result<Self, FlowLayoutError> {
        let unstyled = [FlowInlineRun {
            range: 0..text.len(),
            style: FlowInlineStyle::default(),
            link: None,
            math: None,
        }];
        let runs = if runs.is_empty() && !text.is_empty() {
            &unstyled[..]
        } else {
            runs
        };
        validate_ranges(text, runs)?;
        let mut out = Self {
            text: String::new(),
            runs: Vec::new(),
            images: HashMap::new(),
        };
        let mut cursor = 0;
        let mut run_index = 0;
        for occurrence in occurrences {
            if occurrence.range.start < cursor
                || occurrence.range.end < occurrence.range.start
                || text.get(occurrence.range.clone()).is_none()
            {
                return Err(FlowLayoutError::InvalidShapedRun);
            }
            out.append_text(text, runs, cursor..occurrence.range.start, &mut run_index)?;
            let image = sources.prepare(occurrence.request_id, size, width, span)?;
            let start = out.text.len();
            out.text.push('\u{fffc}');
            out.images.insert(out.runs.len(), image);
            out.runs.push(FlowInlineRun {
                range: start..out.text.len(),
                style: if styled {
                    occurrence.style
                } else {
                    FlowInlineStyle::default()
                },
                link: if styled {
                    occurrence.link.clone()
                } else {
                    None
                },
                math: None,
            });
            cursor = occurrence.range.end;
        }
        out.append_text(text, runs, cursor..text.len(), &mut run_index)?;
        Ok(out)
    }

    fn append_text(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        range: Range<usize>,
        run_index: &mut usize,
    ) -> Result<(), FlowLayoutError> {
        let mut start = range.start;
        while start < range.end {
            while runs
                .get(*run_index)
                .is_some_and(|run| run.range.end <= start)
            {
                *run_index += 1;
            }
            let spec = runs
                .get(*run_index)
                .filter(|run| run.range.start <= start && run.range.end > start)
                .ok_or(FlowLayoutError::InvalidShapedRun)?;
            let end = spec.range.end.min(range.end);
            if spec.math.is_some() && (start != spec.range.start || end != spec.range.end) {
                return Err(FlowLayoutError::InvalidShapedRun);
            }
            let output_start = self.text.len();
            self.text.push_str(&text[start..end]);
            self.runs.push(FlowInlineRun {
                range: output_start..self.text.len(),
                style: spec.style,
                link: spec.link.clone(),
                math: spec.math,
            });
            start = end;
        }
        Ok(())
    }
}

impl<F: ?Sized> Reflow<'_, F>
where
    F: FnMut(&str, f32, FlowTextRole, FlowInlineStyle) -> Result<OwnedTextRun, String>,
{
    #[allow(clippy::too_many_arguments)]
    pub(super) fn inline_image_text(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        images: &[FlowInlineImage],
        sources: &Sources<'_>,
        x: f32,
        y: f32,
        width: f32,
        size: f32,
        leading: f32,
        role: FlowTextRole,
        color: &str,
        span: SourceSpan,
    ) -> Result<f32, FlowLayoutError> {
        if images.is_empty() {
            return self.inline_text(text, runs, x, y, width, size, leading, role, color, span);
        }
        let prepared = Composition::new(
            text,
            runs,
            images,
            sources,
            self.inline_styles,
            size,
            width,
            span,
        )?;
        self.inline_atomic_text(
            &prepared.text,
            &prepared.runs,
            prepared.images,
            x,
            y,
            width,
            size,
            leading,
            role,
            color,
            span,
        )
    }

    pub(super) fn inline_image_measures(
        &mut self,
        text: &str,
        runs: &[FlowInlineRun],
        images: &[FlowInlineImage],
        sources: &Sources<'_>,
        role: FlowTextRole,
        width: f32,
    ) -> Result<(f64, f64), FlowLayoutError> {
        let prepared = Composition::new(
            text,
            runs,
            images,
            sources,
            self.inline_styles,
            self.options.body_size,
            width,
            SourceSpan::default(),
        )?;
        self.inline_atomic_measures(&prepared.text, &prepared.runs, prepared.images, role, width)
    }
}
