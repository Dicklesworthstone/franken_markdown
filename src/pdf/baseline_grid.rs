//! Opt-in, fixed-point body baselines shared by measurement and placement.
//!
//! A row's baseline advance and total advance are integral grid pitches. Its
//! non-discardable mathematical/footing depth remains below the baseline; the
//! following gap absorbs the remainder of that pitch. The body bottom is also
//! aligned, so a page-note region has the same phase as ordinary body text.
//! Running margin bands and the internals of figures have independent geometry.

use super::*;
use crate::BaselineGrid;

#[derive(Clone, Copy)]
pub(super) struct PageGrid {
    pitch: i64,
    origin: i64,
    bottom: i64,
}

impl PageGrid {
    pub fn new(grid: BaselineGrid, origin: f32, bottom: f32) -> Self {
        Self {
            pitch: i64::from(grid.spacing_milli_points()),
            origin: milli(origin),
            bottom: outward(bottom),
        }
    }

    /// Keep both ends in the same fixed-point space. Reconstructing the top
    /// from raw f32 margins can lose a milli-point from a full grid page.
    pub fn capacity_above(self, bottom: f32) -> LayoutUnit {
        let capacity = (self.origin - milli(bottom)).clamp(0, i64::from(i32::MAX));
        LayoutUnit::from_milli_points(capacity as i32)
    }

    pub fn spacing(self) -> f32 {
        points(self.pitch)
    }
}

#[derive(Clone, Copy)]
pub(super) struct LineGrid {
    pitch: i64,
    /// From the preceding grid edge to this row's text baseline.
    advance: i64,
    leading: i64,
    gap: i64,
    natural_gap: f32,
    /// All painted content, including panel padding, rules and figure boxes.
    ink_above: i64,
    ink_below: i64,
    /// Text/figure ink used for separating rows; adjacent panel fills may join.
    text_above: i64,
    text_below: i64,
    /// A list label on a figure has its own baseline near the row's top.
    marker_ink: Option<(i64, i64)>,
    clearance: i64,
    bottom_guard: i64,
}

impl LineGrid {
    pub fn leading(self) -> f32 {
        points(self.leading)
    }

    pub fn natural_gap(self) -> f32 {
        self.natural_gap
    }

    fn marker_advance(self, size: f32, quote: bool) -> i64 {
        let above = self.marker_ink.map_or(0, |ink| ink.0);
        let above = if quote {
            above.max(outward(size * 0.85)) + outward(QUOTE_BG_PAD_V)
        } else {
            above
        };
        round_up(outward(size * 1.32).max(above + self.clearance), self.pitch)
    }

    pub fn marker_offset(self, size: f32, quote: bool) -> f32 {
        points(self.advance - self.marker_advance(size, quote))
    }

    pub fn height(self) -> LayoutUnit {
        LayoutUnit::from_milli_points((self.leading + self.gap).min(i64::from(i32::MAX)) as i32)
    }
}

fn milli(value: f32) -> i64 {
    (f64::from(value) * 1000.0).round() as i64
}

fn outward(value: f32) -> i64 {
    (f64::from(value.max(0.0)) * 1000.0).ceil() as i64
}

fn points(value: i64) -> f32 {
    (value as f64 / 1000.0) as f32
}

fn round_up(value: i64, pitch: i64) -> i64 {
    ((value.max(0) + pitch - 1) / pitch) * pitch
}

fn invalid(message: &str) -> RenderError {
    RenderError::InvalidInput(format!("pdf_baseline_grid: {message}"))
}

/// Grid admission precedes page fitting and the ordinary API's geometry
/// sanitization: opting in cannot silently change invalid margins or fonts.
pub(super) fn validate_options(opts: &PdfOptions) -> Result<()> {
    if opts.theme.page.baseline_grid.is_none() {
        return Ok(());
    }
    if opts.fit_to_pages.is_some_and(|pages| pages > 0) {
        return Err(RenderError::InvalidInput(
            "pdf_baseline_grid_incompatible: baseline grids cannot be combined with fit_to_pages; remove the page-fit target or disable the grid".to_string(),
        ));
    }
    let page = opts.theme.page;
    let [width, height] = [page.size.width_pt, page.size.height_pt];
    let [top, right, bottom, left] = [
        page.margins.top_pt,
        page.margins.right_pt,
        page.margins.bottom_pt,
        page.margins.left_pt,
    ];
    if [width, height]
        .iter()
        .any(|value| !value.is_finite() || !(MIN_PAGE_DIM..=14_400.0).contains(value))
        || [top, right, bottom, left]
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        || width - left - right < MIN_CONTENT_DIM
        || height - top - bottom < MIN_CONTENT_DIM
    {
        return Err(invalid(
            "page geometry must leave a finite printable body without clamping",
        ));
    }
    Ok(())
}

/// Measure the exact source faces used by emission. The font descriptor's
/// descent is retained as a conservative floor even for all-uppercase lines.
/// It also keeps validation meaningful before and after glyph subsetting.
fn measure(line: &Line, faces: &Faces, scratch: &mut ShapeScratch) -> LineGrid {
    let size = line
        .image
        .as_ref()
        .and_then(|image| image.marker_size)
        .unwrap_or(line.size);
    let mut above = line.text_ink.0;
    let mut below = line.text_ink.1;
    for seg in &line.segs {
        if let Some(done) = seg.task {
            // Accessible marker text is invisible; the painted checkbox has
            // a minimum physical size and a stroke independent of its font.
            let ink = TaskCheckboxGeometry::new(size, done).ink();
            above = above.max(ink.0);
            below = below.max(ink.1);
        }
        if is_inline_math(seg.slot) {
            if let Some(formula) =
                inline_math_fit::placement(&seg.text, size, seg.slot == F_DISPLAY_MATH)
            {
                above = above.max(formula.ascent);
                below = below.max(formula.descent);
            }
            continue;
        }
        if seg.slot == F_IMAGE {
            if let Some(image) = inline_image::image_box(&seg.text, size) {
                above = above.max(image.height - image.descent);
                below = below.max(image.descent);
            }
            continue;
        }
        let face = faces.face(seg.slot);
        let scale = size / f32::from(face.font.units_per_em.max(1));
        // Descriptors are emitted in 1/1000 em; round outward here too.
        below = below.max((-f32::from(face.font.descent) * scale).max(0.0));
        let run = shape_run_with_scratch(face, &seg.text, scratch);
        if let Some(positioned) = &run.positioned {
            let ink = positioned.ink(font_size_of(size));
            above = above.max(ink.0);
            below = below.max(ink.1);
        } else {
            for id in run.glyphs {
                if let Some(bbox) = face.font.glyph_bbox(id) {
                    above = above.max(f32::from(bbox[3]).max(0.0) * scale);
                    below = below.max((-f32::from(bbox[1])).max(0.0) * scale);
                }
            }
        }
    }
    let marker_ink = line
        .image
        .as_ref()
        .and_then(|image| image.marker_size)
        .map(|_| (outward(above), outward(below)));
    let mut text_above = above;
    let mut text_below = below;
    if let Some(image) = &line.image {
        // A figure is a box at the row baseline. Its internal glyph positions
        // are not individually snapped and its dimensions are never scaled.
        above = image.height_pt;
        below = 0.0;
        text_above = above;
        text_below = below;
    }
    if line.rule {
        above = above.max(line.size * 0.5 + 0.35);
    }
    for stroke in &line.table_footing {
        below = below.max(stroke.below + 0.35);
    }
    if line.bg != 0 {
        above = above.max((line.size * PANEL_ASCENT_FRAC).max(line.text_ink.0) + PANEL_PAD_V);
        below = below.max((line.size * PANEL_DESCENT_FRAC).max(line.text_ink.1) + PANEL_PAD_V);
    }
    if line.shade {
        let (top, bottom) = spacing::table_bounds(line);
        above = above.max(top);
        below = below.max(bottom);
    } else if line.spacing.leading.is_some() {
        // Header rows have no tint, but their physical cell padding has the
        // same page and baseline constraints as a shaded body row.
        above += line.spacing.padding_top;
        below += line.spacing.padding_bottom;
    }
    if !line.quote_bars.is_empty() {
        if line.image.is_none() {
            above = above.max(line.size * 0.85);
            below = below.max(line.size * 0.20);
        }
        above += QUOTE_BG_PAD_V;
        below += QUOTE_BG_PAD_V;
    }
    if line.bg == 0
        && !line.rule
        && line
            .segs
            .iter()
            .any(|seg| seg.slot == F_MONO && !seg.text.trim().is_empty())
    {
        above = above.max(line.size * 0.74);
        below = below.max(line.size * 0.26);
    }
    LineGrid {
        pitch: 0,
        advance: 0,
        leading: 0,
        gap: 0,
        natural_gap: line.gap_after,
        ink_above: outward(above),
        ink_below: outward(below),
        text_above: outward(text_above),
        text_below: outward(text_below),
        marker_ink,
        clearance: 0,
        bottom_guard: 0,
    }
}

fn lift(line: &Line) -> i64 {
    outward(line_baseline_lift(line))
}

/// Row-local requirements used to choose the document-wide grid context.
/// Object descent already contributes to the row's non-discardable lift; only
/// the remaining ink needs clearance from the next row or the body boundary.
fn required_clearance(line: &Line, metrics: LineGrid) -> (i64, i64) {
    let depth = lift(line);
    let marker_below = metrics.marker_ink.map_or(0, |ink| ink.1);
    let marker_bound = marker_below
        + if metrics.marker_ink.is_some() && !line.quote_bars.is_empty() {
            outward(QUOTE_BG_PAD_V)
        } else {
            0
        };
    (
        (metrics.text_below.max(marker_below) - depth).max(0),
        (metrics.ink_below.max(marker_bound) - depth).max(0),
    )
}

fn quantize(lines: &mut [Line], pitch: i64, clearance: i64, bottom_guard: i64) {
    for line in lines {
        let Some(mut grid) = line.grid else { continue };
        // Notes and measured alternatives may already carry metrics. A block
        // can still add a final gap after measuring its text; detect that edit.
        if grid.pitch == 0 || line.gap_after != points(grid.gap) {
            grid.natural_gap = line.gap_after;
        }
        let depth = lift(line);
        let natural_advance = outward(natural_line_leading(line)).saturating_sub(depth);
        grid.pitch = pitch;
        grid.clearance = clearance;
        grid.advance = round_up(natural_advance.max(grid.ink_above + clearance), pitch);
        if let Some(size) = line.image.as_ref().and_then(|image| image.marker_size) {
            grid.advance = grid
                .advance
                .max(grid.marker_advance(size, !line.quote_bars.is_empty()));
        }
        grid.leading = grid.advance + depth;
        grid.gap = round_up(grid.leading + outward(grid.natural_gap), pitch) - grid.leading;
        grid.clearance = clearance;
        grid.bottom_guard = bottom_guard;
        line.gap_after = points(grid.gap);
        line.grid = Some(grid);
    }
}

/// Add block spacing to the source gap, even when this row has already been
/// snapped. Adding it to the snapped gap would round the same space twice.
pub(super) fn add_natural_gap(line: &mut Line, amount: f32) {
    if let Some(grid) = &mut line.grid {
        grid.natural_gap += amount;
        line.gap_after = grid.natural_gap;
    } else {
        line.gap_after += amount;
    }
}

/// Called after block spacing is final, before either page planner. Reapplying
/// it is idempotent, including notes measured early for foot-region admission.
pub(super) fn apply(lines: &mut [Line], grid: Option<BaselineGrid>, faces: &Faces) {
    let Some(grid) = grid else { return };
    apply_regions(&mut [lines], grid, faces);
}

/// Body and page-note regions are measured separately, but their final
/// baselines share one clearance and bottom guard. Quantize all admitted
/// regions together before using their heights to reserve page-foot space.
pub(super) fn apply_regions(regions: &mut [&mut [Line]], grid: BaselineGrid, faces: &Faces) {
    let mut scratch = ShapeScratch::default();
    for line in regions.iter_mut().flat_map(|region| region.iter_mut()) {
        if line.grid.is_none() {
            line.grid = Some(measure(line, faces, &mut scratch));
        }
    }
    let mut clearance = 0;
    let mut bottom_guard = 0;
    for line in regions.iter().flat_map(|region| region.iter()) {
        if let Some(metrics) = line.grid {
            let (required, guard) = required_clearance(line, metrics);
            clearance = clearance.max(required);
            bottom_guard = bottom_guard.max(guard);
        }
    }
    for region in regions {
        quantize(
            region,
            i64::from(grid.spacing_milli_points()),
            clearance,
            bottom_guard,
        );
    }
}

/// A page-sized figure may need fitting after captions and the document's
/// grid clearance are known. Re-measure its real box and fixed-size list label
/// in that same grid context; shrinking artwork cannot relax other rows' ink
/// guards or change the document's baseline phase.
pub(super) fn remeasure_figure(line: &mut Line, faces: &Faces, context: LineGrid) {
    line.grid = Some(measure(line, faces, &mut ShapeScratch::default()));
    quantize(
        std::slice::from_mut(line),
        context.pitch,
        context.clearance,
        context.bottom_guard,
    );
}

/// A paragraph alternative has already been measured in its real fonts. Its
/// final gap, guard and clearance must match the finalized surrounding body.
pub(super) fn finalize_alternative(lines: &mut [Line], baseline: &Line) {
    if let Some(grid) = baseline.grid {
        // Quotes attach their bars/background after paragraph shaping. The
        // candidate's glyphs are already measured, but its newly transferred
        // decoration needs the same bounds as the finalized baseline shape.
        for line in &mut *lines {
            if !line.quote_bars.is_empty()
                && let Some(metrics) = &mut line.grid
            {
                metrics.ink_above =
                    metrics.text_above.max(outward(line.size * 0.85)) + outward(QUOTE_BG_PAD_V);
                metrics.ink_below =
                    metrics.text_below.max(outward(line.size * 0.20)) + outward(QUOTE_BG_PAD_V);
            }
        }
        quantize(lines, grid.pitch, grid.clearance, grid.bottom_guard);
    }
}

/// An optional shape cannot enlarge the finalized document's grid context.
/// Moving an object to another row can change the residual descent after its
/// lift, even though its own dimensions are unchanged. Reject that shape before
/// page selection rather than invalidate otherwise valid surrounding rows.
/// Call after final spacing and quote decoration have been transferred.
pub(super) fn alternative_fits_clearance(lines: &[Line], baseline: &Line) -> bool {
    let Some(context) = baseline.grid else {
        return lines.iter().all(|line| line.grid.is_none());
    };
    context.pitch > 0
        && lines.iter().all(|line| {
            line.grid.is_some_and(|metrics| {
                let (clearance, guard) = required_clearance(line, metrics);
                metrics.pitch == context.pitch
                    && clearance <= context.clearance
                    && guard <= context.bottom_guard
            })
        })
}

/// The original bottom and origin live in PageGrid, so every caller may safely
/// request this adjustment without compounding the reserved descender space.
pub(super) fn page_for_lines(mut page: PageGeom, lines: &[Line]) -> PageGeom {
    if let Some(grid) = page.grid {
        let guard = lines
            .first()
            .and_then(|line| line.grid)
            .map_or(0, |line| line.bottom_guard);
        let capacity = (grid.origin - grid.bottom - guard).max(0);
        let bottom = grid.origin - capacity / grid.pitch * grid.pitch;
        page.bottom = points(bottom);
    }
    page
}

fn height_milli<'a>(lines: impl Iterator<Item = &'a Line>) -> i64 {
    lines.fold(0_i64, |height, line| {
        let row = line.grid.map_or_else(
            || outward(natural_line_leading(line) + line.gap_after),
            |grid| grid.leading + grid.gap,
        );
        height.saturating_add(row)
    })
}

pub(super) fn height<'a>(lines: impl Iterator<Item = &'a Line>) -> f32 {
    points(height_milli(lines))
}

pub(super) fn place<'a>(
    lines: impl Iterator<Item = &'a Line>,
    top: f32,
    placed: &mut Vec<Placed<'a>>,
) {
    place_at(lines, milli(top), placed);
}

/// Sum note rows before conversion to points. Repeated f32 additions on a
/// long fractional-pitch note can otherwise shift its entire region off-grid.
pub(super) fn place_notes<'a>(
    lines: impl Iterator<Item = &'a Line> + Clone,
    bottom: f32,
    placed: &mut Vec<Placed<'a>>,
) {
    let top = milli(bottom) + height_milli(lines.clone());
    place_at(lines, top, placed);
}

fn place_at<'a>(
    lines: impl Iterator<Item = &'a Line>,
    mut cursor: i64,
    placed: &mut Vec<Placed<'a>>,
) {
    for line in lines {
        if let Some(grid) = line.grid {
            placed.push(Placed {
                line,
                y: points(cursor - grid.advance),
            });
            cursor -= grid.leading + grid.gap;
        } else {
            // Keep the row observable to validation; never discard content if
            // a future layout path forgets to install its grid metrics.
            cursor -= outward(natural_line_leading(line));
            placed.push(Placed {
                line,
                y: points(cursor + lift(line)),
            });
            cursor -= outward(line.gap_after);
        }
    }
}

/// Reject an impossible grid before emitting any PDF objects. Validate the
/// actual pager output, including repeated headers and separately placed notes,
/// rather than assuming the optimal planner accepted every structural request.
pub(super) fn validate_layout(
    lines: &[Line],
    page: PageGeom,
    plan: Option<&PageBreakPlan>,
) -> Result<()> {
    let Some(grid) = page.grid else { return Ok(()) };
    let effective = page_for_lines(page, lines);
    // Raw geometry has already passed admission. Even one remaining grid
    // row is useful on a short page; validate its actual painted ink below.
    if !lines.is_empty() && grid.capacity_above(effective.bottom) == LayoutUnit::ZERO {
        return Err(invalid(
            "grid pitch and ink clearance leave no printable body baseline",
        ));
    }
    let notes = PageNotes::scan(lines);
    let mut start = 0;
    let mut emitted = false;
    while let Some(placed) =
        next_placed_page(lines, &mut start, page, &mut emitted, plan, notes.as_ref())
    {
        let mut previous_bottom = f32::INFINITY;
        for placed in placed {
            let Some(metrics) = placed.line.grid else {
                return Err(invalid("a body row has no admitted grid metrics"));
            };
            let mut top = placed.y + points(metrics.ink_above);
            let mut bottom = placed.y - points(metrics.ink_below);
            let mut text_top = placed.y + points(metrics.text_above);
            let mut text_bottom = placed.y - points(metrics.text_below);
            if let Some((above, below)) = metrics.marker_ink {
                let (size, marker_y) = line_text_position(placed.line, placed.y);
                text_top = text_top.max(marker_y + points(above));
                text_bottom = text_bottom.min(marker_y - points(below));
                let (above, below) = if placed.line.quote_bars.is_empty() {
                    (points(above), points(below))
                } else {
                    (
                        points(above).max(size * 0.85) + QUOTE_BG_PAD_V,
                        points(below).max(size * 0.20) + QUOTE_BG_PAD_V,
                    )
                };
                top = top.max(marker_y + above);
                bottom = bottom.min(marker_y - below);
            }
            if !top.is_finite()
                || !bottom.is_finite()
                || top > points(grid.origin) + 0.01
                || bottom < points(grid.bottom) - 0.01
            {
                return Err(invalid(
                    "content cannot fit on the configured grid without leaving the body margins",
                ));
            }
            if metrics.text_above > 0 || metrics.text_below > 0 || metrics.marker_ink.is_some() {
                if text_top > previous_bottom + 0.01 {
                    return Err(invalid(
                        "content cannot fit on the configured grid without overlapping rows",
                    ));
                }
                previous_bottom = text_bottom;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod alternative_tests {
    use super::*;

    #[test]
    fn exact_planner_keeps_the_last_milli_point_of_a_full_grid_page() {
        let mut theme = Theme::default();
        theme.page.size.height_pt = 419.29;
        theme.page.margins.top_pt = 37.533_51;
        theme.page.margins.bottom_pt = 36.0;
        theme.page.baseline_grid = Some(BaselineGrid::from_points(10.151).unwrap());
        let page = page_for_lines(PageGeom::from_theme(&theme), &[]);
        // Rounded origin 381.757pt, final grid edge 36.623pt: 34 pitches.
        assert_eq!(
            joint_pagination::options(page).page_capacity,
            LayoutUnit::from_milli_points(34 * 10_151)
        );
    }

    fn row() -> Line {
        Line {
            size: 10.0,
            gap_after: 0.0,
            rule: false,
            rule_x: 0.0,
            quote_bars: Vec::new(),
            bg: 0,
            shade: false,
            flow: FlowMark::default(),
            page_break_before: false,
            list_path: Vec::new(),
            table_cols: Vec::new(),
            table_source_row: None,
            table_footing: Vec::new(),
            heading_source: None,
            text_ink: (0.0, 0.0),
            spacing: Default::default(),
            grid: Some(LineGrid {
                pitch: 14_000,
                advance: 14_000,
                leading: 14_000,
                gap: 0,
                natural_gap: 0.0,
                ink_above: 8_000,
                ink_below: 5_000,
                text_above: 8_000,
                text_below: 3_000,
                marker_ink: None,
                clearance: 3_000,
                bottom_guard: 5_000,
            }),
            hyphenated: false,
            right_protrusion: 0.0,
            segs: Vec::new(),
            image: None,
        }
    }

    #[test]
    fn alternatives_must_fit_both_existing_global_ink_limits() {
        let baseline = row();
        assert!(alternative_fits_clearance(
            std::slice::from_ref(&baseline),
            &baseline,
        ));
        let mut candidate = baseline.clone();
        candidate.grid.as_mut().unwrap().text_below = 2_000;
        candidate.grid.as_mut().unwrap().ink_below = 4_000;
        assert!(alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        candidate.grid.as_mut().unwrap().text_below = 3_001;
        assert!(!alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        candidate.grid.as_mut().unwrap().text_below = 2_000;
        candidate.grid.as_mut().unwrap().ink_below = 5_001;
        assert!(!alternative_fits_clearance(&[candidate], &baseline));
    }

    #[test]
    fn regrouping_deep_ink_cannot_reuse_insufficient_global_clearance() {
        let baseline = row();
        let mut candidate = baseline.clone();
        // This row's deep positioned ink contributes 5pt of non-discardable
        // lift. Its 8pt text and 10pt painted descents therefore fit the
        // document's existing 3pt clearance and 5pt bottom guard exactly.
        candidate.text_ink.1 = 8.0;
        candidate.grid.as_mut().unwrap().text_below = 8_000;
        candidate.grid.as_mut().unwrap().ink_below = 10_000;
        assert!(alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        // After reflow the deep run may be on another row, while this row
        // still has the measured font-descent floor. Losing its lift cannot
        // silently enlarge the already finalized surrounding document.
        candidate.text_ink.1 = 0.0;
        assert!(!alternative_fits_clearance(&[candidate], &baseline));
    }

    #[test]
    fn alternatives_require_matching_finalized_grid_metrics() {
        let baseline = row();
        let mut candidate = baseline.clone();
        candidate.grid = None;
        assert!(!alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        candidate.grid = baseline.grid;
        candidate.grid.as_mut().unwrap().pitch += 1;
        assert!(!alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        candidate.grid.as_mut().unwrap().pitch = 0;
        assert!(!alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &baseline,
        ));
        assert!(!alternative_fits_clearance(
            std::slice::from_ref(&candidate),
            &candidate,
        ));
        let mut nongrid = baseline.clone();
        nongrid.grid = None;
        assert!(alternative_fits_clearance(
            std::slice::from_ref(&nongrid),
            &nongrid,
        ));
        assert!(!alternative_fits_clearance(&[baseline], &nongrid));
    }
}
