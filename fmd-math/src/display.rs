//! Width-dependent rows and explicit labels on standalone display formulas.
//!
//! The ordinary math tree and intrinsic layout API keep their existing shape.
//! A display owns one optional text-mode label, and its host supplies the width
//! of the containing column when placing that label. No document counter or
//! automatic equation numbering is inferred here.

use crate::{Engine, Layout, MathError, Node, NodeKind, PathSeg, Placed};

/// A standalone formula and its optional explicit `\tag` / `\tag*` label.
///
/// Both trees retain byte spans into the original source. The label is parsed
/// in text mode, including the parentheses supplied by `\tag`; `\tag*` leaves
/// those parentheses out. A label belongs to the complete display, not a row
/// inside an alignment or a nested formula.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayFormula {
    pub(crate) body: Node,
    pub(crate) tag: Option<Node>,
}

impl DisplayFormula {
    /// The ordinary math tree, with the explicit label separated out.
    #[must_use]
    pub fn body(&self) -> &Node {
        &self.body
    }

    /// The label's text-mode tree, including any generated parentheses.
    #[must_use]
    pub fn tag(&self) -> Option<&Node> {
        self.tag.as_ref()
    }

    /// Serialize the complete label as inline MathML, retaining text styling,
    /// escaped characters and any explicit math islands in its text argument.
    #[must_use]
    pub fn tag_mathml(&self) -> Option<String> {
        self.tag.as_ref().map(crate::mathml::to_label_mathml)
    }

    pub(crate) fn multline_rows(&self) -> Option<&[Vec<Node>]> {
        let NodeKind::List(items) = &self.body.kind else {
            return None;
        };
        match items.as_slice() {
            [
                Node {
                    kind: NodeKind::Environment { name, rows, .. },
                    ..
                },
            ] if name == "multline*" => Some(rows),
            _ => None,
        }
    }
}

pub(crate) fn validate_width(width: f64) -> Result<(), MathError> {
    if width.is_finite() && width > 0.0 && width <= 1_000_000.0 {
        Ok(())
    } else {
        Err(invalid(
            "display width must be finite, positive and at most 1000000 em",
        ))
    }
}

fn invalid(what: &str) -> MathError {
    MathError::Malformed {
        what: what.to_owned(),
        at: 0,
    }
}

const LABEL_GAP_EM: f64 = 1.0;

/// Measure the tag once for reserving its space and placing its ink at the edge.
pub(crate) struct MeasuredTag {
    layout: Layout,
    bounds: Bounds,
}

impl MeasuredTag {
    pub(crate) fn new(engine: &Engine, layout: Layout) -> Result<Self, MathError> {
        let bounds = Bounds::of(engine, &layout)?;
        Ok(Self { layout, bounds })
    }

    fn gutters(&self) -> f64 {
        2.0 * (self.bounds.width() + LABEL_GAP_EM)
    }

    pub(crate) fn body_width(&self, width: f64) -> f64 {
        (width - self.gutters()).max(0.01)
    }

    /// Keep the equation centered in the complete column and its tag at the right
    /// edge. A symmetric tag gutter makes these two requirements compatible. If
    /// the column is narrower than the pair's minimum size, return that minimum
    /// width: the host can apply its normal bounded fitting/overflow policy to the
    /// complete formula, without overlapping its label or silently dropping text.
    pub(crate) fn compose(
        self,
        engine: &Engine,
        mut body: Layout,
        width: f64,
    ) -> Result<Layout, MathError> {
        let equation = Bounds::of(engine, &body)?;
        let width = width.max(equation.width() + self.gutters());
        let Self {
            mut layout,
            bounds: label,
        } = self;
        validate_width(width)?;
        let body_x = (width - equation.width()) * 0.5 - equation.left;
        let tag_x = width - label.right;
        let tag_y = (equation.top + equation.bottom - label.top - label.bottom) * 0.5;
        translate(&mut body, body_x, 0.0);
        translate(&mut layout, tag_x, tag_y);

        append(&mut body, layout);
        body.width = width;
        body.height = equation.top.max(label.top + tag_y);
        body.depth = -equation.bottom.min(label.bottom + tag_y);
        Ok(body)
    }
}

/// Authored multline rows use the real host column: first left, last right,
/// interior rows centered. A lone row is centered. Bounds include intentional
/// space and actual ink, so negative kerns and tall constructions cannot
/// overlap an adjacent row or escape the measure returned for host fitting.
pub(crate) fn multline(
    engine: &Engine,
    rows: Vec<Layout>,
    width: f64,
) -> Result<Layout, MathError> {
    const EDGE_GAP_EM: f64 = 1.0;
    let bounds = rows
        .iter()
        .map(|row| Bounds::of(engine, row))
        .collect::<Result<Vec<_>, _>>()?;
    let width = bounds
        .iter()
        .map(|row| row.width() + 2.0 * EDGE_GAP_EM)
        .fold(width, f64::max);
    validate_width(width)?;
    let mut layout = Layout {
        width,
        ..Layout::default()
    };
    let Some(first) = bounds.first() else {
        return Ok(layout);
    };
    let c = engine.constants();
    let mut baselines = vec![0.0; rows.len()];
    for i in 1..rows.len() {
        let pitch = (c.baseline_skip + c.jot)
            .max(-bounds[i - 1].bottom + bounds[i].top + c.line_skip + c.jot);
        baselines[i] = baselines[i - 1] - pitch;
    }
    let top = first.top;
    let bottom = bounds
        .last()
        .zip(baselines.last())
        .map_or(0.0, |(row, baseline)| row.bottom + baseline);
    let shift = c.axis_height - (top + bottom) * 0.5;
    let mut extent = Bounds::default();
    extent.add(0.0, top + shift)?;
    extent.add(width, bottom + shift)?;
    layout.height = extent.top;
    layout.depth = -extent.bottom;
    let count = rows.len();
    for (i, ((mut row, bounds), baseline)) in
        rows.into_iter().zip(bounds).zip(baselines).enumerate()
    {
        let x = if count == 1 || (i > 0 && i + 1 < count) {
            (width - bounds.width()) * 0.5 - bounds.left
        } else if i == 0 {
            EDGE_GAP_EM - bounds.left
        } else {
            width - EDGE_GAP_EM - bounds.right
        };
        translate(&mut row, x, baseline + shift);
        append(&mut layout, row);
    }
    Ok(layout)
}

fn append(target: &mut Layout, mut source: Layout) {
    let glyph_offset = target.glyphs.len();
    let rule_offset = target.rules.len();
    let path_offset = target.paths.len();
    target
        .order
        .extend(source.order.into_iter().map(|placed| match placed {
            Placed::Glyph(index) => Placed::Glyph(glyph_offset + index),
            Placed::Rule(index) => Placed::Rule(rule_offset + index),
            Placed::Path(index) => Placed::Path(path_offset + index),
        }));
    target.glyphs.append(&mut source.glyphs);
    target.rules.append(&mut source.rules);
    target.paths.append(&mut source.paths);
}

fn translate(layout: &mut Layout, x: f64, y: f64) {
    for glyph in &mut layout.glyphs {
        glyph.x += x;
        glyph.y += y;
    }
    for rule in &mut layout.rules {
        rule.x += x;
        rule.y += y;
    }
    for path in &mut layout.paths {
        for contour in &mut path.contours {
            contour.start.0 += x;
            contour.start.1 += y;
            for segment in &mut contour.segments {
                match segment {
                    PathSeg::Line { to } => {
                        to.0 += x;
                        to.1 += y;
                    }
                    PathSeg::Quad { ctrl, to } => {
                        ctrl.0 += x;
                        ctrl.1 += y;
                        to.0 += x;
                        to.1 += y;
                    }
                }
            }
        }
    }
}

/// Tighten an attachment's advance box around both nominal space and
/// actual ink. Preserve its baseline and translate negative bearings once.
/// Share the same geometry checks used to reserve an equation label.
pub(crate) fn enclose(
    engine: &Engine,
    mut boxx: crate::mbox::MBox,
) -> Result<crate::mbox::MBox, MathError> {
    let mut layout = Layout {
        width: boxx.width,
        height: boxx.height,
        depth: boxx.depth,
        ..Layout::default()
    };
    boxx.flatten_into(0.0, 0.0, &mut layout);
    let bounds = Bounds::of(engine, &layout)?;
    for child in &mut boxx.children {
        child.dx -= bounds.left;
    }
    boxx.width = bounds.width();
    boxx.height = bounds.top;
    boxx.depth = -bounds.bottom;
    Ok(boxx)
}

#[derive(Default)]
struct Bounds {
    left: f64,
    right: f64,
    bottom: f64,
    top: f64,
}

impl Bounds {
    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn add(&mut self, x: f64, y: f64) -> Result<(), MathError> {
        if !x.is_finite() || !y.is_finite() || x.abs() > 1_000_000.0 || y.abs() > 1_000_000.0 {
            return Err(invalid(
                "display geometry exceeds the finite coordinate limit",
            ));
        }
        self.left = self.left.min(x);
        self.right = self.right.max(x);
        self.bottom = self.bottom.min(y);
        self.top = self.top.max(y);
        Ok(())
    }

    fn of(engine: &Engine, layout: &Layout) -> Result<Self, MathError> {
        let mut bounds = Self::default();
        // Keep intentional phantom/advance space as well as ink. Negative
        // kerns, italic overhangs and constructed paths cannot enter the label
        // gutter merely because they lie outside the nominal advance box.
        bounds.add(0.0, -layout.depth)?;
        bounds.add(layout.width, layout.height)?;
        for glyph in &layout.glyphs {
            let font = engine
                .faces()
                .font(glyph.face)
                .ok_or(MathError::UnmappedChar {
                    ch: glyph.ch,
                    span: glyph.span,
                })?;
            if let Some(bbox) = font.glyph_bbox(glyph.gid) {
                let scale = glyph.size / f64::from(font.units_per_em.max(1));
                bounds.add(
                    glyph.x + f64::from(bbox[0]) * scale,
                    glyph.y + f64::from(bbox[1]) * scale,
                )?;
                bounds.add(
                    glyph.x + f64::from(bbox[2]) * scale,
                    glyph.y + f64::from(bbox[3]) * scale,
                )?;
            }
        }
        for rule in &layout.rules {
            bounds.add(rule.x, rule.y)?;
            bounds.add(rule.x + rule.width, rule.y + rule.height)?;
        }
        for path in &layout.paths {
            for contour in &path.contours {
                bounds.add(contour.start.0, contour.start.1)?;
                for segment in &contour.segments {
                    match segment {
                        PathSeg::Line { to } => bounds.add(to.0, to.1)?,
                        PathSeg::Quad { ctrl, to } => {
                            bounds.add(ctrl.0, ctrl.1)?;
                            bounds.add(to.0, to.1)?;
                        }
                    }
                }
            }
        }
        Ok(bounds)
    }
}
