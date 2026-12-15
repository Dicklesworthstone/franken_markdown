//! The layout engine: Appendix-G placement over the synthesized metrics.
//!
//! [`Engine::typeset`] runs the whole ratified pipeline — parse → classify
//! → layout(Ctx) → [`Layout`] — with the constructions implemented from
//! TeX's published rules (The TeXbook, Appendix G): generalized fractions
//! (rule 15), scripts with the simultaneous-scripts clash rules (rule 18),
//! radicals (rule 11), accents (rule 12), big-operator limits (rules
//! 13/13a, reused for the `\overset` family exactly as amsmath defines
//! them), and `\left…\right` sizing (rule 19). Every parameter comes from
//! [`MathConstants`] scaled by the current style's size factor — the
//! analogue of TeX reading fontdimens from the current size's fonts.
//!
//! **Determinism.** Layout arithmetic is pure f64 addition, subtraction,
//! multiplication, division, and comparison — no transcendental function
//! is ever called — so the same string and face set produce bit-identical
//! layouts on every platform.
//!
//! **Delimiter mechanism (ADR-0005), complete.** Natural glyph when it
//! covers the rule-19 target; uniform scaling up to the `1.25×` ceiling;
//! the parametric drawn-path construction beyond ([`crate::drawn`], the
//! mainline) — no requested size can fail, by construction. The same
//! module serves the drawn surd and the stretchy over/under constructions
//! (`\overbrace`, `\underbrace`, `\overrightarrow`, `\overleftarrow`,
//! `\widehat`, `\widetilde`).
//!
//! **Environments** (the matrix family, `cases`, `array` with column
//! specs, the `align*` class) lay out through the grid engine: shared
//! column measurement, per-column alignment, `\baselineskip`/`\lineskip`
//! row stacking (`\jot`-opened for `align`), `\vcenter` axis centering,
//! and the rule-19 delimiter wrap for the delimited matrices.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{PoisonError, RwLock};

use crate::atom::{AtomClass, classify_list, spacing_in_style};
use crate::error::{BudgetKind, Budgets, MathError};
use crate::faces::{
    FACE_BOLD, FACE_ITALIC, FACE_MATH_EXTENSION, FACE_MATH_ITALIC, FACE_MATH_SYMBOLS, FACE_REGULAR,
    FACE_ROMAN_7, FACE_ROMAN_10, FACE_SANS, FACE_SYMBOLS, FACE_TYPEWRITER, FaceSet, GlyphMetrics,
    accent_spacing_fallback, alphabet_map, default_math_chain, glyph_metrics, kern_em,
};
use crate::mbox::{
    BoxKind, Color, FaceId, GlueSpec, Layout, MBox, MNode, PathContour, PathSeg, Positioned,
};
use crate::metrics::MathConstants;
use crate::node::{
    AccentKind, CancelKind, Delim, DelimSize, FracSpec, FragmentKind, Length, LengthUnit, Limits,
    LineAlign, LogoKind, MathFont, Node, NodeKind, PhantomKind, SpaceKind, Span, StackKind,
    TextStyle,
};
use crate::style::{Style, StyleCtx};

/// The layout engine: a face roster plus the calibrated math constants.
pub struct Engine {
    faces: FaceSet,
    consts: MathConstants,
    /// Memoized [`faces::glyph_metrics`](crate::faces::glyph_metrics) per
    /// `(face, gid)`: one lazily-grown slot vector per face. The roster is
    /// immutable after construction and `glyph_metrics` reads only font
    /// tables, so the value at a slot is a constant — a warm memo returns
    /// bit-identical metrics to a cold computation (pinned by the
    /// warm-engine determinism test). Math documents resolve to few
    /// distinct glyphs repeated across many spans, so the memo turns each
    /// repeat from a `hmtx` + `glyf` re-decode into one Vec read. An
    /// `RwLock`, not a `RefCell`, so one `Engine` stays `Send + Sync` and
    /// can be shared by threads laying out in parallel.
    glyph_memo: RwLock<Vec<Vec<Option<GlyphMetrics>>>>,
    /// The input and output budgets every typeset call enforces.
    budgets: Budgets,
}

impl Engine {
    /// Build an engine over a face roster with the CM constants and the
    /// default [`Budgets`].
    #[must_use]
    pub fn new(faces: FaceSet) -> Self {
        Self {
            faces,
            consts: crate::metrics::CM,
            glyph_memo: RwLock::new(Vec::new()),
            budgets: Budgets::DEFAULT,
        }
    }

    /// This engine with other input and output budgets.
    #[must_use]
    pub fn with_budgets(mut self, budgets: Budgets) -> Self {
        self.budgets = budgets;
        self
    }

    /// The budgets every typeset call enforces.
    #[must_use]
    pub fn budgets(&self) -> Budgets {
        self.budgets
    }

    /// The engine over the bundled sovereign face set.
    ///
    /// # Errors
    ///
    /// Propagates a bundled-face parse failure (build corruption).
    #[cfg(feature = "bundled-faces")]
    pub fn bundled() -> Result<Self, fmd_font::FontError> {
        Ok(Self::new(FaceSet::bundled()?))
    }

    /// The face roster.
    #[must_use]
    pub fn faces(&self) -> &FaceSet {
        &self.faces
    }

    /// The math constants in force.
    #[must_use]
    pub fn constants(&self) -> &MathConstants {
        &self.consts
    }

    /// The Appendix-G parameters TeX reads in `ctx`'s style (franken_manim
    /// fm-giir).
    ///
    /// Read from the optical fonts loaded at the actual point size,
    /// including the script sizes selected by a size declaration.
    fn consts_at(&self, ctx: &LayCtx) -> MathConstants {
        self.consts.at(10.0 * ctx.size())
    }

    /// Typeset a math-mode string at the given outer style.
    ///
    /// # Errors
    ///
    /// Parse errors pass through; layout adds [`MathError::UnmappedChar`]
    /// for characters no face covers, named layout-pending errors for the
    /// extensions bead's constructs, and [`MathError::Budget`] for a string
    /// over this engine's input budget or a layout over its glyph or
    /// path-segment budget.
    pub fn typeset(&self, source: &str, style: Style) -> Result<Layout, MathError> {
        let root = crate::parse::parse_math_with(
            source,
            crate::parse::empty_macros(),
            self.budgets.max_input_bytes,
        )?;
        self.finish(&root, StyleCtx::new(style), true, None, true)
    }

    /// Typeset a standalone display and its optional explicit `\tag` label.
    ///
    /// `width_em` is the containing column's width in ems of the host's base
    /// math size. The equation stays centered and its upright label is placed
    /// at the right edge, separated by at least one em of actual ink clearance.
    /// If the pair cannot fit, the returned width grows to its minimum safe
    /// measure; the host can then fit or scroll the complete formula. Neither
    /// the formula nor its label is dropped. A standalone `multline*` uses
    /// the column for its authored left/center/right rows. Standalone `align*`
    /// and bare alignment rows share spare space between their equation pairs.
    /// Other untagged formulas retain their intrinsic display layout.
    ///
    /// # Errors
    /// As [`Self::typeset`], plus invalid containing widths and the standalone
    /// tag restrictions documented by [`crate::parse_display`]. Combined body
    /// and label output remains subject to this engine's existing budgets.
    pub fn typeset_display(&self, source: &str, width_em: f64) -> Result<Layout, MathError> {
        crate::display::validate_width(width_em)?;
        let display = crate::parse::parse_display_with(source, self.budgets.max_input_bytes)?;
        let tag = display
            .tag()
            .map(|tag| {
                let layout = self.finish(tag, StyleCtx::new(Style::Text), false, None, true)?;
                crate::display::MeasuredTag::new(self, layout)
            })
            .transpose()?;
        let width = tag
            .as_ref()
            .map_or(width_em, |tag| tag.body_width(width_em));
        let body = if let Some(rows) = display.multline_rows() {
            self.typeset_multline(rows, width)?
        } else {
            self.finish(
                &display.body,
                StyleCtx::new(Style::Display),
                true,
                Some(width),
                true,
            )?
        };
        let Some(tag) = tag else {
            return Ok(body);
        };
        let layout = tag.compose(self, body, width_em)?;
        self.check_output_budgets(&layout)?;
        Ok(layout)
    }

    fn typeset_multline(&self, rows: &[Vec<Node>], width: f64) -> Result<Layout, MathError> {
        let mut layouts = Vec::with_capacity(rows.len());
        let mut usage = (0, 0);
        for row in rows {
            // The display parser rejects alignment tabs, so each row has
            // exactly one cell with its original source span.
            let Some(cell) = row.first() else {
                continue;
            };
            let layout = self.finish(cell, StyleCtx::new(Style::Display), true, None, true)?;
            usage = self.check_output_budget_usage(&layout, usage)?;
            layouts.push(layout);
        }
        crate::display::multline(self, layouts, width)
    }

    /// Typeset a TexText-contract string (text mainland + math islands).
    ///
    /// # Errors
    ///
    /// As [`Engine::typeset`].
    pub fn typeset_text(&self, source: &str) -> Result<Layout, MathError> {
        let root = crate::parse::parse_text_mode_with(
            source,
            crate::parse::empty_macros(),
            self.budgets.max_input_bytes,
        )?;
        self.finish(&root, StyleCtx::new(Style::Text), false, None, true)
    }

    /// [`Engine::typeset`], against a macro set (a preamble pack and/or
    /// caller definitions).
    ///
    /// # Errors
    ///
    /// As [`Engine::typeset`], plus the macro-expansion errors.
    pub fn typeset_with_macros(
        &self,
        source: &str,
        style: Style,
        macros: &crate::macros::MacroSet,
    ) -> Result<Layout, MathError> {
        let root = crate::parse::parse_math_with(source, macros, self.budgets.max_input_bytes)?;
        self.finish(&root, StyleCtx::new(style), true, None, macros.ligatures())
    }

    /// [`Engine::typeset_text`], against a macro set.
    ///
    /// # Errors
    ///
    /// As [`Engine::typeset_with_macros`].
    pub fn typeset_text_with_macros(
        &self,
        source: &str,
        macros: &crate::macros::MacroSet,
    ) -> Result<Layout, MathError> {
        let root =
            crate::parse::parse_text_mode_with(source, macros, self.budgets.max_input_bytes)?;
        self.finish(
            &root,
            StyleCtx::new(Style::Text),
            false,
            macros.line_width(),
            macros.ligatures(),
        )
    }

    /// Lay out a parsed root. `align_rows`: the root is the Tex surface,
    /// whose `\\` lines are align* rows; false for TexText paragraphs.
    /// `line_width`: the host's measure in ems. On the Tex surface it spaces
    /// outer equation pairs; on the TexText surface it wraps paragraphs.
    fn finish(
        &self,
        root: &Node,
        ctx: StyleCtx,
        align_rows: bool,
        line_width: Option<f64>,
        text_kerns: bool,
    ) -> Result<Layout, MathError> {
        let items = match &root.kind {
            NodeKind::List(items) => items.as_slice(),
            _ => std::slice::from_ref(root),
        };
        let wide_accent_widths = RefCell::new(HashMap::new());
        let ctx = LayCtx {
            style: ctx,
            alphabet: None,
            text_alphabet: None,
            text_mode: !align_rows,
            text_kerns,
            decl_size: 1.0,
            display_glue: DisplayGlue::Normal,
            line_stretch: 1.0,
            align_rows,
            in_display: align_rows,
            color: None,
            line_width: if align_rows { None } else { line_width },
            wide_accent_widths: &wide_accent_widths,
        };
        let boxx = if align_rows {
            self.math_root(items, root.span, ctx, line_width)?
        } else {
            // TexText's mainland is flush left (`\raggedright`); the
            // alignment environments set their own.
            let paragraph = line_width.map(|width| Paragraph {
                width,
                align: LineAlign::Left,
            });
            self.paragraph(items, ctx, paragraph)?
        };
        let mut layout = Layout {
            width: boxx.width,
            height: boxx.height,
            depth: boxx.depth,
            ..Layout::default()
        };
        boxx.flatten_into(0.0, 0.0, &mut layout);
        self.check_output_budgets(&layout)?;
        Ok(layout)
    }

    /// Only the outer display can spend the host column's unused space.
    /// Matrices, inline aligned groups and individual cells keep their own
    /// intrinsic widths when nested inside an equation.
    fn math_root(
        &self,
        items: &[Node],
        span: Span,
        ctx: LayCtx,
        column: Option<f64>,
    ) -> Result<MBox, MathError> {
        if items
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Linebreak | NodeKind::AlignTab))
        {
            return self.align_star_rows(items, ctx, span, column.unwrap_or(LINE_WIDTH));
        }
        if let Some(width) = column
            && let [
                Node {
                    kind: NodeKind::Environment { name, spec, rows },
                    span,
                },
            ] = items
            && name == "align*"
        {
            let mut plan = self.environment_plan(name, spec.as_deref(), ctx, *span)?;
            plan.grid.display_width = Some(width);
            return self.grid(rows, plan.cells, &plan.grid, *span);
        }
        self.hlist(items, ctx)
    }

    /// The output budgets: a layout placing more glyphs or drawing more path
    /// segments than this engine allows is refused, pointing at the source of
    /// the first primitive past the limit.
    fn check_output_budgets(&self, layout: &Layout) -> Result<(), MathError> {
        self.check_output_budget_usage(layout, (0, 0)).map(|_| ())
    }

    /// Count each row once while building a composite display. Checking only
    /// individual rows would let a many-row formula bypass the output limits;
    /// repeatedly rescanning the accumulated display would be quadratic.
    fn check_output_budget_usage(
        &self,
        layout: &Layout,
        (glyphs, mut segments): (usize, usize),
    ) -> Result<(usize, usize), MathError> {
        let Budgets {
            max_glyphs,
            max_path_segments,
            ..
        } = self.budgets;
        if let Some(glyph) = layout.glyphs.get(max_glyphs.saturating_sub(glyphs)) {
            return Err(MathError::Budget {
                kind: BudgetKind::Glyphs,
                limit: max_glyphs,
                at: glyph.span.start,
            });
        }
        for path in &layout.paths {
            segments = segments.saturating_add(
                path.contours
                    .iter()
                    .map(|contour| contour.segments.len())
                    .fold(0_usize, usize::saturating_add),
            );
            if segments > max_path_segments {
                return Err(MathError::Budget {
                    kind: BudgetKind::PathSegments,
                    limit: max_path_segments,
                    at: path.span.start,
                });
            }
        }
        Ok((glyphs.saturating_add(layout.glyphs.len()), segments))
    }
}

/// The full layout context threaded through the recursion.
#[derive(Clone, Copy)]
struct LayCtx<'a> {
    style: StyleCtx,
    alphabet: Option<MathFont>,
    /// The surrounding text face survives an inline math island. Text
    /// commands in math still read that font's spacing parameters.
    text_alphabet: Option<MathFont>,
    /// Laying text (islands, `\text` bodies): letters stay upright.
    text_mode: bool,
    /// The active font control permits text pair kerns. Math kerns are
    /// independent of the text ligature-disable policy.
    text_kerns: bool,
    /// The size-declaration factor (`\small` …), group-scoped: multiplies
    /// the style's own factor, exactly like LaTeX's current size setting
    /// the design size every fontdimen is read from.
    decl_size: f64,
    /// Normal/small/footnote size declarations reset the display skip
    /// registers; other sizes retain their current values (size10.clo).
    display_glue: DisplayGlue,
    /// \baselinestretch for subsequent stacked lines (\doublespacing).
    line_stretch: f64,
    /// Whether stacked `\\` lines are the Tex surface's align* rows, which
    /// amsmath opens up by \jot. False for TexText paragraphs.
    align_rows: bool,
    /// amsmath's `\if@display`: the material sits in display math. The Tex
    /// surface is the Reference's align*, whose `\everydisplay` sets it, and
    /// inline math inside a display (an align* cell, a `\text` island) keeps
    /// it. In TexText it holds only inside `$$…$$` islands and the display
    /// environments (align*, gather*, equation*).
    in_display: bool,
    /// The `\color` in force, group-scoped like the size declaration;
    /// `None` leaves the consumer's own colour.
    color: Option<Color>,
    /// The TexText paragraphs' line width, ems (`\linewidth`): the
    /// mainland and the alignment environments break lines wider than it.
    line_width: Option<f64>,
    /// Per-call text-style measurements used by amsfonts' wide accents.
    /// Memoizing them prevents nested accents from relaying out their
    /// complete nuclei exponentially. No cache survives this input tree.
    wide_accent_widths: &'a WideAccentWidths,
}

type WideAccentWidths = RefCell<HashMap<WideAccentWidthKey, Vec<WideAccentWidth>>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DisplayGlue {
    Normal,
    Small,
    Footnote,
}

struct WideAccentWidth {
    node: Node,
    width: f64,
}

/// Geometry-affecting context of a text-style measurement. The stored
/// node is also compared on a hit: macro expansions can share spans.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct WideAccentWidthKey {
    span: Span,
    alphabet: Option<u8>,
    text_alphabet: Option<u8>,
    text_mode: bool,
    text_kerns: bool,
    decl_size: u64,
    display_glue: DisplayGlue,
    line_stretch: u64,
    align_rows: bool,
    in_display: bool,
    line_width: Option<u64>,
}

/// A paragraph's line: its width, ems, and alignment
/// (franken_manim fm-texttext-line-breaking-r11-bfdx).
#[derive(Clone, Copy)]
struct Paragraph {
    width: f64,
    align: LineAlign,
}

impl LayCtx<'_> {
    fn size(&self) -> f64 {
        crate::metrics::math_size(self.style.style, self.decl_size)
    }
    fn text_points(self) -> Option<f64> {
        self.text_mode.then(|| 10.0 * self.size())
    }
    fn text_size(self) -> f64 {
        if self.text_mode {
            self.size()
        } else {
            self.decl_size
        }
    }
    fn map(self, f: impl FnOnce(StyleCtx) -> StyleCtx) -> Self {
        Self {
            style: f(self.style),
            ..self
        }
    }
}

/// One laid atom with the metadata scripts and kerning need.
struct Laid {
    boxx: MBox,
    /// Synthesized italic correction of the trailing glyph, ems.
    italic: f64,
    /// Set when the box is a single character glyph (rule 18's u=v=0 case,
    /// and the kerning pass).
    char_glyph: Option<(FaceId, u16)>,
}

enum LineItem {
    Atom { laid: Laid, class: AtomClass },
    Glue(GlueSpec),
}

/// A paragraph row keeps the first and last baseline separately: a
/// multi-row display is not an inline vcenter with one baseline.
struct TextRow<'a> {
    boxx: MBox,
    ctx: LayCtx<'a>,
    display: bool,
    display_indent: f64,
    baseline_span: f64,
    above: f64,
    below: f64,
}

struct TextFlow<'a> {
    pending: Vec<LineItem>,
    space_factor: u16,
    rows: Vec<TextRow<'a>>,
    after_display: bool,
}

impl Engine {
    /// Lay out a horizontal list: split at `\\` into stacked lines; within
    /// a line, walk atoms with their effective classes, inserting the
    /// inter-atom glue of the spacing table and font kerns between
    /// adjacent same-face character glyphs. Declarations (style switches,
    /// size changes) persist across the line split: `\\` does not end the
    /// enclosing group.
    fn hlist(&self, items: &[Node], ctx: LayCtx) -> Result<MBox, MathError> {
        self.paragraph(items, ctx, None)
    }

    /// [`Self::hlist`] for TexText's mainland: with a [`Paragraph`], a line
    /// wider than its width breaks as TeX breaks it.
    fn paragraph(
        &self,
        items: &[Node],
        ctx: LayCtx,
        paragraph: Option<Paragraph>,
    ) -> Result<MBox, MathError> {
        if ctx.text_mode && items.iter().any(Node::contains_text_display) {
            return self.display_paragraph(&[items], ctx, paragraph);
        }
        let mut lines: Vec<(MBox, LayCtx)> = Vec::new();
        let mut ctx = ctx;
        let mut sources: Vec<&[Node]> = items
            .split(|n| matches!(n.kind, NodeKind::Linebreak))
            .collect();
        // A trailing `\\` ends the Tex surface's last align* row without
        // opening an empty one (\crcr), as the environments' rows do. A
        // TexText paragraph's trailing \\ does set an empty line in LaTeX.
        let align_rows = ctx.align_rows && !ctx.text_mode;
        if align_rows && sources.len() > 1 && sources.last().is_some_and(|l| l.is_empty()) {
            sources.pop();
        }
        for line in sources {
            let (boxx, after) = self.line(line, ctx)?;
            ctx = after;
            paragraph_lines(boxx, ctx, paragraph, &mut lines);
        }
        // Mathematics lines are the Tex surface's align* rows, which amsmath
        // opens up by \jot (both skips); text paragraphs keep plain line
        // spacing.
        let jot = if ctx.align_rows && !ctx.text_mode {
            self.consts.jot
        } else {
            0.0
        };
        let align = paragraph.map_or(LineAlign::Left, |p| p.align);
        self.stack_lines(lines, align, jot)
    }

    /// Text displays interrupt the paragraph, including through scoped
    /// groups. Ordinary paragraphs still use the unchanged inline path.
    fn display_paragraph(
        &self,
        sources: &[&[Node]],
        ctx: LayCtx,
        paragraph: Option<Paragraph>,
    ) -> Result<MBox, MathError> {
        let mut flow = TextFlow {
            pending: Vec::new(),
            space_factor: 1000,
            rows: Vec::new(),
            after_display: false,
        };
        let mut ctx = ctx;
        for (index, source) in sources.iter().enumerate() {
            if index != 0 {
                self.end_text_line(&mut flow, ctx, paragraph, false);
            }
            ctx = self.text_flow(source, ctx, paragraph, &mut flow)?;
        }
        if !flow.pending.is_empty() || !flow.after_display {
            self.end_text_line(&mut flow, ctx, paragraph, true);
        }
        let align = paragraph.map_or(LineAlign::Left, |p| p.align);
        let mut width = flow
            .rows
            .iter()
            .map(|row| row.boxx.width)
            .fold(0.0, f64::max);
        let line_width = paragraph.map_or(ctx.line_width.unwrap_or(width), |p| p.width);
        if matches!(align, LineAlign::Left) {
            for row in &flow.rows {
                if row.display {
                    let ink_width = row.boxx.width - row.display_indent;
                    width = width.max((line_width - ink_width).max(0.0) / 2.0 + ink_width);
                }
            }
        }
        let origin = match align {
            LineAlign::Left => 0.0,
            LineAlign::Center => (line_width - width).max(0.0) / 2.0,
            LineAlign::Right => (line_width - width).max(0.0),
        };
        let mut children = Vec::new();
        let mut baseline = 0.0_f64;
        let mut previous: Option<(f64, f64, f64)> = None;
        let mut height = 0.0_f64;
        let mut depth = 0.0_f64;
        for row in flow.rows {
            if let Some((last_depth, span, below)) = previous {
                let natural = self.baseline_skip_at(&row.ctx) * row.ctx.line_stretch;
                // lineskiplimit is zero: use lineskip only when the
                // natural interline glue is negative, not merely small.
                let occupied = last_depth + row.boxx.height;
                let pitch = if natural < occupied {
                    occupied + self.consts.line_skip * row.ctx.size()
                } else {
                    natural
                };
                baseline -= span + pitch + below + row.above;
            } else {
                height = row.boxx.height;
            }
            let dx = if row.display {
                (line_width - (row.boxx.width - row.display_indent)).max(0.0) / 2.0
                    - row.display_indent
                    - origin
            } else {
                match align {
                    LineAlign::Left => 0.0,
                    LineAlign::Center => (line_width - row.boxx.width).max(0.0) / 2.0 - origin,
                    LineAlign::Right => (line_width - row.boxx.width).max(0.0) - origin,
                }
            };
            depth = -baseline + row.boxx.depth;
            previous = Some((
                row.boxx.depth - row.baseline_span,
                row.baseline_span,
                row.below,
            ));
            children.push(Positioned {
                dx,
                dy: baseline,
                node: MNode::Box(row.boxx),
            });
        }
        Ok(MBox {
            kind: BoxKind::Vertical,
            width,
            height,
            depth,
            children,
        })
    }

    fn end_text_line<'a>(
        &self,
        flow: &mut TextFlow<'a>,
        ctx: LayCtx<'a>,
        paragraph: Option<Paragraph>,
        force: bool,
    ) {
        if flow.after_display && flow.pending.is_empty() && !force {
            return;
        }
        while matches!(flow.pending.last(), Some(LineItem::Glue(glue)) if glue.breakable) {
            flow.pending.pop();
        }
        let boxx = self.assemble_line(std::mem::take(&mut flow.pending), ctx);
        let mut lines = Vec::new();
        paragraph_lines(boxx, ctx, paragraph, &mut lines);
        flow.rows
            .extend(lines.into_iter().map(|(boxx, ctx)| TextRow {
                boxx,
                ctx,
                display: false,
                display_indent: 0.0,
                baseline_span: 0.0,
                above: 0.0,
                below: 0.0,
            }));
        flow.space_factor = 1000;
        flow.after_display = false;
    }

    fn text_flow<'a>(
        &self,
        items: &[Node],
        mut ctx: LayCtx<'a>,
        paragraph: Option<Paragraph>,
        flow: &mut TextFlow<'a>,
    ) -> Result<LayCtx<'a>, MathError> {
        let mut start = 0;
        for (index, node) in items.iter().enumerate() {
            if !node.contains_text_display() && !matches!(node.kind, NodeKind::Linebreak) {
                continue;
            }
            ctx = self.line_items(
                &items[start..index],
                ctx,
                &mut flow.pending,
                &mut flow.space_factor,
            )?;
            if node.is_text_display() {
                let consecutive = flow.after_display && flow.pending.is_empty();
                if !consecutive {
                    self.end_text_line(flow, ctx, paragraph, true);
                }
                let (boxx, baseline_span, display_indent) = self.text_display(node, ctx)?;
                let line_width =
                    paragraph.map_or(ctx.line_width.unwrap_or(LINE_WIDTH), |p| p.width);
                let display_left = (line_width - (boxx.width - display_indent)).max(0.0) / 2.0;
                let short = (consecutive
                    || (paragraph.is_none_or(|p| matches!(p.align, LineAlign::Left))
                        && flow.rows.last().is_some_and(|last| {
                            last.boxx.width
                                + 2.0 * self.interword_font(ctx).param(6) * ctx.text_size()
                                <= display_left
                        })))
                    && !matches!(&node.kind, NodeKind::Environment { name, .. } if name != "equation*");
                let (above, below) = self.display_skips(ctx, short);
                flow.rows.push(TextRow {
                    boxx,
                    ctx,
                    display: true,
                    display_indent,
                    baseline_span,
                    above,
                    below,
                });
                flow.after_display = true;
                flow.space_factor = 1000;
            } else {
                match &node.kind {
                    NodeKind::Linebreak => self.end_text_line(flow, ctx, paragraph, false),
                    NodeKind::List(body) => {
                        self.text_flow(body, ctx, paragraph, flow)?;
                    }
                    NodeKind::TextStyled { style, body } => {
                        self.text_flow(body, text_style_ctx(*style, ctx), paragraph, flow)?;
                        // This scoped flow bypasses atom_items, so preserve
                        // the same closing \check@icr it applies to ordinary
                        // slanted text, including \nocorrlist punctuation.
                        if let Some(correction) =
                            slanted_text_correction(node, items.get(index + 1), ctx)
                        {
                            flow.pending.push(LineItem::Glue(GlueSpec {
                                natural: correction,
                                stretch: 0.0,
                                shrink: 0.0,
                                breakable: false,
                            }));
                        }
                    }
                    _ => unreachable!("display containment only traverses text groups"),
                }
            }
            start = index + 1;
        }
        self.line_items(
            &items[start..],
            ctx,
            &mut flow.pending,
            &mut flow.space_factor,
        )
    }

    /// Natural (unstretched) size10.clo display glue, in base ems.
    fn display_skips(&self, ctx: LayCtx, short: bool) -> (f64, f64) {
        let (long, short_below) = match ctx.display_glue {
            DisplayGlue::Small => (0.85, 0.4),
            DisplayGlue::Footnote => (0.6, 0.3),
            DisplayGlue::Normal => (1.0, 0.6),
        };
        if short {
            (0.0, short_below * ctx.line_stretch)
        } else {
            (long * ctx.line_stretch, long * ctx.line_stretch)
        }
    }

    fn text_display(&self, node: &Node, ctx: LayCtx) -> Result<(MBox, f64, f64), MathError> {
        if let NodeKind::Environment { name, spec, rows } = &node.kind {
            let mut plan = self.environment_plan(name, spec.as_deref(), ctx, node.span)?;
            plan.grid.first_baseline = true;
            plan.grid.text_display = true;
            let mut boxx = self.grid(rows, plan.cells, &plan.grid, node.span)?;
            let span = boxx
                .children
                .iter()
                .map(|child| -child.dy)
                .fold(0.0, f64::max);
            // A display halign's initial centring kern contributes to its
            // natural advance; trailing fill is glue. Keep that advance
            // separate from the formula's ink width when centring rows.
            let indent = (ctx.line_width.unwrap_or(LINE_WIDTH) - boxx.width).max(0.0) / 2.0;
            // Bare typeset_text has no declared paragraph measure: keep
            // its standalone formula advance (including amsmath kerns).
            if name != "equation*" && ctx.line_width.is_some() {
                for child in &mut boxx.children {
                    child.dx += indent;
                }
                boxx.width += indent;
                Ok((boxx, span, indent))
            } else {
                Ok((boxx, span, 0.0))
            }
        } else {
            Ok((self.lay_node(node, ctx)?.boxx, 0.0, 0.0))
        }
    }

    /// Stack laid lines, each with the context it ended in: baseline to
    /// baseline is \baselineskip (grown when boxes would come closer than
    /// \lineskip), read at each line's own size, opened up by `jot`. Each
    /// line takes `align` within the widest. The box baseline is the first
    /// line's; one line is returned as it is.
    fn stack_lines(
        &self,
        mut lines: Vec<(MBox, LayCtx)>,
        align: LineAlign,
        jot: f64,
    ) -> Result<MBox, MathError> {
        if lines.len() == 1 {
            return lines
                .pop()
                .map(|(boxx, _)| boxx)
                .ok_or(MathError::Malformed {
                    what: "internal: empty line vector".to_owned(),
                    at: 0,
                });
        }
        let width = lines.iter().map(|(line, _)| line.width).fold(0.0, f64::max);
        let mut children = Vec::new();
        let mut baseline = 0.0_f64;
        let mut prev_depth = 0.0_f64;
        let mut depth = 0.0_f64;
        let mut height = 0.0_f64;
        for (i, (line, ctx)) in lines.into_iter().enumerate() {
            let size = ctx.size();
            if i == 0 {
                height = line.height;
            } else {
                // setspace's \baselinestretch scales the natural skip; the
                // \lineskip floor still applies unstretched.
                let natural = self.baseline_skip_at(&ctx) * ctx.line_stretch + jot * size;
                let min_gap = prev_depth + line.height + (self.consts.line_skip + jot) * size;
                baseline -= natural.max(min_gap);
            }
            depth = (-baseline) + line.depth;
            prev_depth = line.depth;
            let dx = match align {
                LineAlign::Left => 0.0,
                LineAlign::Center => (width - line.width) / 2.0,
                LineAlign::Right => width - line.width,
            };
            children.push(Positioned {
                dx,
                dy: baseline,
                node: MNode::Box(line),
            });
        }
        Ok(MBox {
            kind: BoxKind::Vertical,
            width,
            height,
            depth,
            children,
        })
    }

    /// LaTeX's \baselineskip at `ctx`'s size, ems. Each size command of
    /// size10.clo sets its own skip, which is not 1.2 times its size
    /// (\Large is 14.4 pt on 18 pt, \huge 20.74 pt on 25 pt); the script
    /// styles scale it.
    fn baseline_skip_at(&self, ctx: &LayCtx) -> f64 {
        let declared = [
            (0.5, 0.6),
            (0.7, 0.8),
            (0.8, 0.95),
            (0.9, 1.1),
            (1.2, 1.4),
            (1.44, 1.8),
            (1.728, 2.2),
            (2.074, 2.5),
            (2.488, 3.0),
        ]
        .iter()
        .find(|(size, _)| (ctx.decl_size - size).abs() < 1e-9)
        .map_or(self.consts.baseline_skip * ctx.decl_size, |&(_, skip)| skip);
        declared * ctx.style.style.size_factor()
    }

    /// One line of a horizontal list; also returns the context after the
    /// line's declarations, so `\\`-separated lines inherit them.
    ///
    /// Every nesting level passes through this loop, so its frame keeps only
    /// the declarations and the recursion; the glue arithmetic, the text
    /// runs and the assembly pass are methods of their own (see
    /// [`Self::lay_node`]).
    fn line<'a>(&self, items: &[Node], outer: LayCtx<'a>) -> Result<(MBox, LayCtx<'a>), MathError> {
        let mut laid_items = Vec::new();
        let mut space_factor = 1000;
        let ctx = self.line_items(items, outer, &mut laid_items, &mut space_factor)?;
        Ok((self.assemble_line(laid_items, ctx), ctx))
    }

    fn line_items<'a>(
        &self,
        items: &[Node],
        outer: LayCtx<'a>,
        laid_items: &mut Vec<LineItem>,
        space_factor: &mut u16,
    ) -> Result<LayCtx<'a>, MathError> {
        let classes = classify_list(items);
        let mut ctx = outer;
        // TeX's \spacefactor: the characters before a space size it.
        for (index, (node, class)) in items.iter().zip(classes).enumerate() {
            let factor_before = *space_factor;
            *space_factor = space_factor_through(std::slice::from_ref(node), *space_factor);
            match &node.kind {
                NodeKind::StyleChange(style) => {
                    ctx = ctx.map(|_| StyleCtx::new(*style));
                }
                NodeKind::SizeChange(factor) => {
                    ctx.decl_size = *factor;
                    if (*factor - 1.0).abs() < 1e-9 {
                        ctx.display_glue = DisplayGlue::Normal;
                    } else if (*factor - 0.9).abs() < 1e-9 {
                        ctx.display_glue = DisplayGlue::Small;
                    } else if (*factor - 0.8).abs() < 1e-9 {
                        ctx.display_glue = DisplayGlue::Footnote;
                    }
                }
                NodeKind::LineSpacing(stretch) => {
                    ctx.line_stretch = *stretch;
                }
                // `\color` colours the rest of the enclosing group; groups
                // laid below inherit it through the context. A colour xcolor
                // does not define is the declaration's own precise error.
                NodeKind::ColorChange(spec) => match &spec.color {
                    Ok(color) => ctx.color = Some(*color),
                    Err(error) => return Err(error.clone()),
                },
                // `\centering` and friends produce no glyphs; a line's
                // alignment is applied where lines are stacked
                // ([`NodeKind::AlignBlock`]), so mid-list the declaration
                // is inert.
                NodeKind::AlignChange(_)
                | NodeKind::AlignTab
                | NodeKind::Fragment(
                    FragmentKind::UnmatchedClose | FragmentKind::RedundantMathShift,
                ) => {}
                NodeKind::Space(kind) => {
                    laid_items.push(LineItem::Glue(self.space_glue(*kind, ctx)));
                }
                // `\hspace` is \hskip glue, a legal break.
                NodeKind::Skip(length) => {
                    laid_items.push(LineItem::Glue(GlueSpec {
                        natural: skip_width(*length, ctx, self.interword_font(ctx)),
                        stretch: 0.0,
                        shrink: 0.0,
                        breakable: true,
                    }));
                }
                NodeKind::DisplayKern {
                    display_mu,
                    text_mu,
                } => {
                    laid_items.push(LineItem::Glue(self.display_kern_glue(
                        *display_mu,
                        *text_mu,
                        ctx,
                    )));
                }
                NodeKind::Tie => {
                    laid_items.push(LineItem::Glue(GlueSpec {
                        natural: self.space_width(ctx),
                        stretch: 0.0,
                        shrink: 0.0,
                        breakable: false,
                    }));
                }
                NodeKind::TextRun { text, char_spans } => {
                    self.text_run_items(
                        text,
                        char_spans,
                        node.span,
                        class.unwrap_or(AtomClass::Ord),
                        factor_before,
                        ctx,
                        laid_items,
                    )?;
                }
                _ => self.atom_items(node, items.get(index + 1), class, ctx, laid_items)?,
            }
        }
        Ok(ctx)
    }

    /// An explicit space's glue.
    fn space_glue(&self, kind: SpaceKind, ctx: LayCtx) -> GlueSpec {
        let eighteenths = f64::from(kind.mu()) / 18.0;
        let font = self.interword_font(ctx);
        let text_size = ctx.text_size();
        let em = if matches!(kind, SpaceKind::ControlSpace) {
            font.space * text_size
        } else if !ctx.text_mode && kind.is_mu_glue() {
            // 18 mu is the math-symbol family's quad at the current style.
            eighteenths * self.consts_at(&ctx).quad * ctx.size()
        } else {
            // Text-font ems use the declared text size even in math scripts.
            eighteenths * font.param(6) * text_size
        };
        let (stretch, shrink) = if matches!(kind, SpaceKind::ControlSpace) {
            (font.param(3) * text_size, font.param(4) * text_size)
        } else {
            (0.0, 0.0)
        };
        GlueSpec {
            natural: em,
            stretch,
            shrink,
            breakable: !kind.is_mu_glue(),
        }
    }

    /// An amsmath display-dependent `\mkern`.
    fn display_kern_glue(&self, display_mu: i32, text_mu: i32, ctx: LayCtx) -> GlueSpec {
        let mu = if ctx.in_display { display_mu } else { text_mu };
        // \mkern's mu, like the mu glue of `space_glue` (§716).
        GlueSpec {
            natural: f64::from(mu) / 18.0 * self.consts_at(&ctx).quad * ctx.size(),
            stretch: 0.0,
            shrink: 0.0,
            breakable: false,
        }
    }

    /// A text run sets word by word: each space is TeX's
    /// interword glue, a legal break. Spaces end kerning, so the
    /// words sit exactly where the whole run would set them.
    #[allow(clippy::too_many_arguments)]
    fn text_run_items(
        &self,
        text: &str,
        char_spans: &[Span],
        span: Span,
        class: AtomClass,
        factor_before: u16,
        ctx: LayCtx,
        laid_items: &mut Vec<LineItem>,
    ) -> Result<(), MathError> {
        let mut factor = factor_before;
        let mut word: Option<(usize, usize)> = None;
        let mut count = 0;
        for (byte, ch) in text.char_indices() {
            if ch == ' ' {
                if let Some((start, first)) = word.take() {
                    let spans = char_spans.get(first..count);
                    laid_items.push(self.text_word(&text[start..byte], spans, span, class, ctx)?);
                }
                laid_items.push(LineItem::Glue(self.interword_glue(ctx, factor)));
            } else {
                word.get_or_insert((byte, count));
                factor = space_factor_after(factor, ch);
            }
            count += 1;
        }
        if let Some((start, first)) = word {
            let spans = char_spans.get(first..count);
            laid_items.push(self.text_word(&text[start..], spans, span, class, ctx)?);
        }
        Ok(())
    }

    /// One atom of a line, with the kerns around it.
    fn atom_items(
        &self,
        node: &Node,
        next: Option<&Node>,
        class: Option<AtomClass>,
        ctx: LayCtx,
        laid_items: &mut Vec<LineItem>,
    ) -> Result<(), MathError> {
        if let Some(kern) = self.multi_integral_kern(node, ctx) {
            laid_items.push(LineItem::Glue(GlueSpec {
                natural: -kern,
                stretch: 0.0,
                shrink: 0.0,
                breakable: false,
            }));
        }
        let mut laid = lone_op_box(node, self.lay_node(node, ctx)?);
        if let Some(color) = ctx.color {
            laid.boxx = colored_box(color, laid.boxx);
        }
        laid_items.push(LineItem::Atom {
            laid,
            class: class.unwrap_or(AtomClass::Ord),
        });
        if let Some(correction) = slanted_text_correction(node, next, ctx) {
            laid_items.push(LineItem::Glue(GlueSpec {
                natural: correction,
                stretch: 0.0,
                shrink: 0.0,
                breakable: false,
            }));
        }
        Ok(())
    }

    /// A line's laid items as one box: inter-atom glue and font kerns.
    fn assemble_line(&self, laid_items: Vec<LineItem>, ctx: LayCtx) -> MBox {
        // The face of each item's successor when that successor is a single
        // character, for rule 17's math_text_char exception below.
        let next_char_face: Vec<Option<FaceId>> = (0..laid_items.len())
            .map(|i| match laid_items.get(i + 1) {
                Some(LineItem::Atom { laid, .. }) => laid.char_glyph.map(|(face, _)| face),
                _ => None,
            })
            .collect();
        // Assemble: inter-atom glue + kerning.
        let mut children = Vec::new();
        let mut x = 0.0_f64;
        let mut height = 0.0_f64;
        let mut depth = 0.0_f64;
        let mut prev: Option<(AtomClass, Option<(FaceId, u16)>)> = None;
        for (index, item) in laid_items.into_iter().enumerate() {
            match item {
                LineItem::Glue(glue) => {
                    x += glue.natural;
                    children.push(Positioned {
                        dx: x,
                        dy: 0.0,
                        node: MNode::Glue(glue),
                    });
                    // Inter-atom spacing looks past glue and kerns to the
                    // previous atom (tex.web §761 keeps r_type across them),
                    // so `a\,=b` gets the thin space and the Ord–Rel thick
                    // space. A font kern needs adjacent characters.
                    prev = prev.map(|(class, _)| (class, None));
                }
                LineItem::Atom { laid, class } => {
                    if let Some((prev_class, prev_glyph)) = prev {
                        let mu = spacing_in_style(prev_class, class, ctx.style.style).mu();
                        x += f64::from(mu) / 18.0 * self.consts_at(&ctx).quad * ctx.size();
                        // make_ord (tex.web §752): an Ord character kerns
                        // with the next atom's character from its font,
                        // whatever that atom's class (`V,` `d f` `f/`).
                        if prev_class == AtomClass::Ord
                            && class != AtomClass::Inner
                            && let (Some((pf, pg)), Some((cf, cg))) = (prev_glyph, laid.char_glyph)
                            && pf == cf
                        {
                            x += self.pair_kern(pf, pg, cg, ctx) * ctx.size();
                        }
                    }
                    height = height.max(laid.boxx.height);
                    depth = depth.max(laid.boxx.depth);
                    // Rule 17 (tex.web §755): a character with no subscript
                    // is followed by a kern of its italic correction, so
                    // `f(` clears the f's overhang. A scripted character
                    // reaches here as a script box, which places its own δ
                    // (rule 18); text mode never kerns. The one exception is
                    // TeX's math_text_char: an Ord followed by another
                    // character of its family, in a font with nonzero
                    // interword space. cmmi, cmsy and cmex (space 0) always
                    // keep δ; cmr and the text faces drop it inside such a
                    // word (`\mathrm{ff}`, `\mathrm{f}(`).
                    let italic_kern = match laid.char_glyph {
                        Some((face, _)) if !ctx.text_mode => {
                            let text_char = class == AtomClass::Ord
                                && self.spaced_face(face)
                                && next_char_face[index] == Some(face);
                            if text_char { 0.0 } else { laid.italic }
                        }
                        _ => 0.0,
                    };
                    let advance = laid.boxx.width + italic_kern;
                    let glyph = laid.char_glyph;
                    children.push(Positioned {
                        dx: x,
                        dy: 0.0,
                        node: MNode::Box(laid.boxx),
                    });
                    x += advance;
                    prev = Some((class, glyph));
                }
            }
        }
        MBox {
            kind: BoxKind::Horizontal,
            width: x,
            height,
            depth,
            children,
        }
    }

    /// A node set as its own formula, as TeX sets array cells, phantoms,
    /// arrow labels, a radical's degree and the bodies of `\overbrace`-style
    /// alignments (each an `\hbox{$…$}` or a `$…$` template): a lone
    /// character keeps its rule-17 italic correction there.
    fn formula_box(&self, node: &Node, ctx: LayCtx) -> Result<MBox, MathError> {
        Ok(self.clean_box(node, ctx)?.boxx)
    }

    /// TeX's clean_box (tex.web §720): a fraction part, script, limit,
    /// radicand, over- or underlined body or accent base laid as its own
    /// list. A lone character's box keeps its italic correction in its
    /// width: §721 frees the kern node but not the width hpack gave the box,
    /// so `\frac{f}{2}`'s numerator and `\tilde f`'s base are f plus δ wide
    /// (real TeX's `\showbox`). The character and its δ stay in the `Laid`
    /// for an accent's skew.
    fn clean_box(&self, node: &Node, ctx: LayCtx) -> Result<Laid, MathError> {
        let mut laid = lone_op_box(node, self.lay_node(node, ctx)?);
        if laid.char_glyph.is_some() && !ctx.text_mode {
            laid.boxx.width += laid.italic;
        }
        Ok(laid)
    }

    /// Lay one node into an atom box.
    ///
    /// This is the recursion's dispatch: every nesting level passes through
    /// it once or twice, so each arm only calls a method of its own. An
    /// unoptimized frame holds every arm's temporaries; with them inline
    /// this frame was 16 KiB, and 64 nested `matrix` environments needed
    /// 3.5 MiB of stack, past a 2 MiB thread's (franken_manim
    /// fm-fmd-math-fuzz-budgets-k8fe; the nesting bound's stack margin).
    fn lay_node(&self, node: &Node, ctx: LayCtx) -> Result<Laid, MathError> {
        match &node.kind {
            // A group holding one scriptless Ord character is that character
            // (tex.web §1186): `{f}(` kerns like `f(`, `{x}^2` scripts like
            // `x^2`, and `\mathrm{f}(` is a word of the text face.
            NodeKind::List(items)
                if matches!(
                    items.as_slice(),
                    [Node {
                        kind: NodeKind::Symbol {
                            class: AtomClass::Ord,
                            ..
                        },
                        ..
                    }]
                ) =>
            {
                self.lay_node(&items[0], ctx)
            }
            NodeKind::List(items) => self.lay_list(items, ctx),
            NodeKind::Symbol {
                ch: ch @ ('…' | '⋯'),
                class: AtomClass::Inner,
            } => self.inner_dots(*ch, node.span, ctx),
            NodeKind::Symbol { ch: '⋮', .. } => self.vdots(node.span, ctx),
            NodeKind::Symbol { ch: '⋱', .. } => self.ddots(node.span, ctx),
            NodeKind::Symbol { ch: '′', .. } => self.prime_atom(node.span, ctx),
            NodeKind::Symbol { ch, .. } => self.char_atom(*ch, node.span, ctx),
            NodeKind::AmsSymbol {
                ch, family, code, ..
            } => self.ams_atom(*ch, *family, *code, node.span, ctx),
            NodeKind::BigOp { ch, integral, .. } => self.big_op(node, *ch, *integral, ctx),
            NodeKind::OpName { name, .. } => self.op_name(name, node.span, ctx),
            NodeKind::TextRun { text, char_spans } => {
                self.word_box(text, node.span, Some(char_spans), ctx, text_face(ctx), true)
            }
            NodeKind::TextEllipsis => self.text_ellipsis(node.span, ctx),
            NodeKind::Text { body } => self.text_body(body, ctx),
            NodeKind::TextStyled { style, body } => self.text_styled(*style, body, node.span, ctx),
            NodeKind::MathIsland { body, display } => self.math_island(body, *display, ctx),
            NodeKind::MathFont { font, body } => self.math_font(*font, body, ctx),
            NodeKind::Scripts {
                base,
                sub,
                sup,
                primes,
            } => self.scripts(base.as_deref(), sub.as_deref(), sup.as_deref(), primes, ctx),
            NodeKind::Frac { num, den, spec } => self.fraction(num, den, *spec, ctx, node.span),
            NodeKind::Radical { index, radicand } => {
                self.radical(index.as_deref(), radicand, ctx, node.span)
            }
            NodeKind::Accent { accent, base } => self.accent(*accent, base, ctx, node.span),
            NodeKind::LeftRight { left, right, body } => self.left_right(left, right, body, ctx),
            NodeKind::SizedDelim { size, delim, .. } => self.sized_delim(*size, delim, ctx),
            NodeKind::Phantom { kind, body } => self.phantom(*kind, body, ctx),
            NodeKind::Boxed { body } => self.boxed(body, node.span, ctx),
            // The class only spaces the atom; the nucleus lays out as itself.
            NodeKind::Classed { body, .. } => self.lay_node(body, ctx),
            NodeKind::Cancel { kind, body } => self.cancel(body, *kind, node.span, ctx),
            NodeKind::CancelTo { target, body } => self.cancel_to(target, body, node.span, ctx),
            NodeKind::SideSet {
                left,
                right,
                operator,
            } => self.side_set(left.as_deref(), right.as_deref(), operator, ctx),
            NodeKind::Logo(kind) => self.logo(*kind, node.span, ctx),
            NodeKind::MathChoice { branches } => {
                self.lay_node(&branches[ctx.style.style.choice_index()], ctx)
            }
            NodeKind::Stack {
                kind,
                annotation,
                base,
            } => self.stack(*kind, annotation, base, ctx),
            NodeKind::XArrow {
                mapsto,
                above,
                below,
            } => self.xarrow(*mapsto, above, below.as_deref(), node.span, ctx),
            NodeKind::Fragment(FragmentKind::StrayRight(delim)) => self.stray_right(delim, ctx),
            NodeKind::Environment { name, spec, rows } => {
                self.environment(name, spec.as_deref(), rows, ctx, node.span)
            }
            NodeKind::AlignBlock { align, lines } => self.align_block(*align, lines, ctx),
            // A declaration outside a list colours nothing, but a colour
            // xcolor does not define is still refused, never dropped.
            NodeKind::ColorChange(crate::node::ColorSpec {
                color: Err(error), ..
            }) => Err(error.clone()),
            NodeKind::Fragment(_)
            | NodeKind::StyleChange(_)
            | NodeKind::SizeChange(_)
            | NodeKind::ColorChange(_)
            | NodeKind::AlignChange(_)
            | NodeKind::LineSpacing(_)
            | NodeKind::Space(_)
            | NodeKind::Skip(_)
            | NodeKind::DisplayKern { .. }
            | NodeKind::Tie
            | NodeKind::Linebreak
            | NodeKind::AlignTab => Ok(Laid {
                boxx: kern_box(0.0),
                italic: 0.0,
                char_glyph: None,
            }),
        }
    }

    // ── lay_node's arms ─────────────────────────────────────────────────

    /// LaTeX's default text ellipsis ends with a kern too. Periods keep
    /// the current mode's face and size; the kern reads the surrounding
    /// text font, even when the command occurs inside mathematics.
    fn text_ellipsis(&self, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let dot = self.char_atom('.', span, ctx)?.boxx;
        let text = LayCtx {
            style: if ctx.text_mode {
                ctx.style
            } else {
                StyleCtx::new(Style::Text)
            },
            alphabet: if ctx.text_mode {
                ctx.alphabet
            } else {
                ctx.text_alphabet
            },
            text_mode: true,
            ..ctx
        };
        let face = text_face(text);
        let stretch = if let Some(font) = self.faces.text_font(face, 10.0 * text.text_size()) {
            font.param(3) * text.text_size()
        } else if face == FACE_TYPEWRITER {
            0.0
        } else {
            // Proportional fallback faces use the CM half-space
            // convention when their own EC fontdimens are unavailable.
            self.char_atom(' ', span, text)?.boxx.width / 2.0
        };
        let advance = dot.width + stretch;
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: 3.0 * advance,
                height: dot.height,
                depth: dot.depth,
                children: [0.0, advance, 2.0 * advance]
                    .map(|dx| Positioned {
                        dx,
                        dy: 0.0,
                        node: MNode::Box(dot.clone()),
                    })
                    .into(),
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A list as one box.
    fn lay_list(&self, items: &[Node], ctx: LayCtx) -> Result<Laid, MathError> {
        Ok(Laid {
            boxx: self.hlist(items, ctx)?,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// Plain TeX's `\ldots` is `\mathinner{\ldotp\ldotp\ldotp}` and
    /// `\cdots` is `\mathinner{\cdotp\cdotp\cdotp}`: three punctuation
    /// dots, thin-spaced outside script styles, with the Inner atom's
    /// own spacing outside. One wide ellipsis glyph is 27-34%
    /// narrower and is one glyph where LaTeX sets three.
    fn inner_dots(&self, ch: char, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let dot = if ch == '…' { '.' } else { '⋅' };
        let dots = [0; 3].map(|_| {
            Node::new(
                NodeKind::Symbol {
                    ch: dot,
                    class: AtomClass::Punct,
                },
                span,
            )
        });
        Ok(Laid {
            boxx: self.hlist(&dots, ctx)?,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// LaTeX's `\vdots` is `\vbox{\baselineskip4\p@ \lineskiplimit\z@
    /// \kern6\p@\hbox{.}\hbox{.}\hbox{.}}`: three text periods on 4 pt
    /// baselines, the lowest on the baseline, under a 6 pt kern
    /// (1.51 em tall in all). Points and \hbox do not scale with the
    /// math style. The single ⋮ glyph is half that tall, its dots
    /// closer.
    fn vdots(&self, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let dot = self.text_period(span, ctx)?;
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: dot.width,
                height: 0.6 + 0.8 + dot.height,
                depth: dot.depth,
                // Top to bottom, the vbox's emission order.
                children: [0.8, 0.4, 0.0]
                    .map(|dy| Positioned {
                        dx: 0.0,
                        dy,
                        node: MNode::Box(dot.clone()),
                    })
                    .into(),
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// LaTeX's `\ddots` is `\mathinner{\mkern1mu\raise7\p@\vbox{\kern7\p@
    /// \hbox{.}}\mkern2mu\raise4\p@\hbox{.}\mkern2mu\raise\p@\hbox{.}
    /// \mkern1mu}`: text periods raised 7, 4 and 1 pt, the highest
    /// under a 7 pt kern, so the box is as tall as `\vdots`.
    fn ddots(&self, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let dot = self.text_period(span, ctx)?;
        let mu = self.consts_at(&ctx).quad * ctx.size() / 18.0;
        let children: Vec<Positioned<MNode>> = [(0.0, 0.7), (1.0, 0.4), (2.0, 0.1)]
            .map(|(i, dy)| Positioned {
                dx: mu + i * (dot.width + 2.0 * mu),
                dy,
                node: MNode::Box(dot.clone()),
            })
            .into();
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: 3.0 * dot.width + 6.0 * mu,
                height: 0.7 + 0.7 + dot.height,
                depth: (dot.depth - 0.1).max(0.0),
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A prime as cmsy's prime character.
    fn prime_atom(&self, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        Ok(Laid {
            boxx: self.tex_prime(span, ctx)?,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A big operator: amsmath's multiple integrals as one atom, the rest
    /// at the display sizes of their class.
    fn big_op(
        &self,
        node: &Node,
        ch: char,
        integral: bool,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        if let Some(count) = multi_integral_count(ch) {
            return self.multi_integral(count, self.limits_active(node, ctx), node.span, ctx);
        }
        let scale = match (ctx.style.style == Style::Display, integral) {
            (true, true) => self.consts.display_integral_scale,
            (true, false) => self.consts.display_op_scale,
            (false, _) => 1.0,
        };
        self.op_glyph(ch, node.span, ctx, scale)
    }

    /// LaTeX's `\log` is `\mathop{\operator@font log}`: the word is a
    /// sub-list, whose last character keeps its italic correction
    /// inside the operator's box (tex.web §752), and a sub-list
    /// nucleus gives make_op no δ of its own (§749).
    fn op_name(&self, name: &str, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let mut laid = self.word_box(name, span, None, ctx, FACE_REGULAR, false)?;
        laid.boxx.width += laid.italic;
        laid.italic = 0.0;
        Ok(laid)
    }

    /// A `\text` body, in text mode.
    fn text_body(&self, body: &[Node], ctx: LayCtx) -> Result<Laid, MathError> {
        Ok(Laid {
            boxx: self.hlist(
                body,
                LayCtx {
                    text_mode: true,
                    ..ctx
                },
            )?,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A `\textbf`/`\emph`/`\underline`-style island, in text mode.
    fn text_styled(
        &self,
        style: TextStyle,
        body: &[Node],
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let styled = text_style_ctx(style, ctx);
        let inner = self.hlist(body, styled)?;
        if matches!(style, TextStyle::Underline) {
            Ok(Laid {
                boxx: self.underline_box(inner, ctx, span),
                italic: 0.0,
                char_glyph: None,
            })
        } else {
            Ok(Laid {
                boxx: inner,
                italic: 0.0,
                char_glyph: None,
            })
        }
    }

    /// A `$…$` or `$$…$$` island in text mode.
    fn math_island(&self, body: &[Node], display: bool, ctx: LayCtx) -> Result<Laid, MathError> {
        // amsmath's `\text` property: an inner math island resumes
        // the SURROUNDING mathematics — script-size text (a
        // `\substack` line, a script position) gets script-size
        // islands. The nominal island style (`$…$` text,
        // `$$…$$` display) applies only when the surroundings are
        // not already smaller: an island never enlarges its text.
        let nominal = if display { Style::Display } else { Style::Text };
        let style = if ctx.style.style.size_factor() < nominal.size_factor() {
            ctx.style.style
        } else {
            nominal
        };
        Ok(Laid {
            boxx: self.hlist(
                body,
                LayCtx {
                    style: StyleCtx {
                        style,
                        cramped: ctx.style.cramped,
                    },
                    alphabet: None,
                    text_mode: false,
                    in_display: ctx.in_display || display,
                    ..ctx
                },
            )?,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A math alphabet (`\mathbf`, `\mathcal`, …) over its body.
    fn math_font(&self, font: MathFont, body: &Node, ctx: LayCtx) -> Result<Laid, MathError> {
        self.lay_node(
            body,
            LayCtx {
                alphabet: Some(font),
                ..ctx
            },
        )
    }

    /// A `\big`-family delimiter at its fixed size.
    fn sized_delim(&self, size: DelimSize, delim: &Delim, ctx: LayCtx) -> Result<Laid, MathError> {
        let target = fixed_delim_target(size) * ctx.size();
        let boxx = self.delimiter_box(delim, target, ctx, DelimSearch::Fixed)?;
        Ok(Laid {
            boxx,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// `\phantom` and its one-dimensional kin: the body's dimensions, no ink.
    fn phantom(&self, kind: PhantomKind, body: &Node, ctx: LayCtx) -> Result<Laid, MathError> {
        let inner = self.formula_box(body, ctx)?;
        let (w, h, d) = match kind {
            PhantomKind::Full => (inner.width, inner.height, inner.depth),
            PhantomKind::Horizontal => (inner.width, 0.0, 0.0),
            PhantomKind::Vertical => (0.0, inner.height, inner.depth),
        };
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: w,
                height: h,
                depth: d,
                children: Vec::new(),
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// `\stackrel`, `\overset` and `\underset`: the annotation as a limit.
    fn stack(
        &self,
        kind: StackKind,
        annotation: &Node,
        base: &Node,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let base_laid = self.lay_node(base, ctx)?;
        let ann_ctx = match kind {
            StackKind::Underset => ctx.map(StyleCtx::sub),
            StackKind::Stackrel | StackKind::Overset => ctx.map(StyleCtx::sup),
        };
        let ann = self.clean_box(annotation, ann_ctx)?;
        let (upper, lower) = match kind {
            StackKind::Underset => (None, Some(ann.boxx)),
            StackKind::Stackrel | StackKind::Overset => (Some(ann.boxx), None),
        };
        Ok(Laid {
            boxx: self.with_limits(base_laid.boxx, upper, lower, ctx, base_laid.italic),
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// amsmath's labeled extensible arrows: the drawn band
    /// stretches to its widest script-style label plus padding
    /// (a bare label still gets a healthy minimum arrow), sits
    /// on the math axis, and takes the labels as limits.
    fn xarrow(
        &self,
        mapsto: bool,
        above: &Node,
        below: Option<&Node>,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let size = ctx.size();
        // amsmath pads the labels with \mkern, so clean_box keeps a
        // lone character's italic correction: they are formula boxes.
        let above_box = self.formula_box(above, ctx.map(StyleCtx::sup))?;
        let below_box = below
            .map(|b| self.formula_box(b, ctx.map(StyleCtx::sub)))
            .transpose()?;
        let label_w = above_box
            .width
            .max(below_box.as_ref().map_or(0.0, |b| b.width));
        let width = (label_w + 0.8 * size).max(1.2 * size);
        let stretch_kind = if mapsto {
            crate::drawn::Stretch::MapstoArrow
        } else {
            crate::drawn::Stretch::RightArrow
        };
        let band = crate::drawn::stretch(stretch_kind, width, size);
        let axis = self.consts_at(&ctx).axis_height * size;
        let band_dy = axis - band.height / 2.0;
        let band_box = MBox {
            kind: BoxKind::Horizontal,
            width,
            height: axis + band.height / 2.0,
            depth: (band.height / 2.0 - axis).max(0.0),
            children: vec![Positioned {
                dx: 0.0,
                dy: band_dy,
                node: MNode::Path {
                    contours: band.contours,
                    span,
                },
            }],
        };
        Ok(Laid {
            boxx: self.with_limits(band_box, Some(above_box), below_box, ctx, 0.0),
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// A stray `\right` fragment: its delimiter as a character, or the
    /// null delimiter's space.
    fn stray_right(&self, delim: &Delim, ctx: LayCtx) -> Result<Laid, MathError> {
        if let Some(ch) = delim.ch {
            self.char_atom(ch, delim.span, ctx)
        } else {
            Ok(Laid {
                boxx: kern_box(self.consts.null_delimiter_space),
                italic: 0.0,
                char_glyph: None,
            })
        }
    }

    /// `flushleft` / `center` / `flushright`: paragraph lines in
    /// the block's alignment. Their `\\` is LaTeX's \par, so
    /// declarations carry from line to line, and under a line
    /// width a line wider than it breaks as TeX breaks it. The
    /// block keeps its first line's baseline, as a paragraph does.
    fn align_block(
        &self,
        align: LineAlign,
        lines: &[Node],
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let paragraph = ctx.line_width.map(|width| Paragraph { width, align });
        if ctx.text_mode && lines.iter().any(Node::contains_text_display) {
            let sources: Vec<_> = lines
                .iter()
                .map(|line| match &line.kind {
                    NodeKind::List(items) => items.as_slice(),
                    _ => std::slice::from_ref(line),
                })
                .collect();
            return Ok(Laid {
                boxx: self.display_paragraph(&sources, ctx, paragraph)?,
                italic: 0.0,
                char_glyph: None,
            });
        }
        let mut laid = Vec::new();
        let mut line_ctx = ctx;
        for line in lines {
            let items = match &line.kind {
                NodeKind::List(items) => items.as_slice(),
                _ => std::slice::from_ref(line),
            };
            let (boxx, after) = self.line(items, line_ctx)?;
            line_ctx = after;
            paragraph_lines(boxx, after, paragraph, &mut laid);
        }
        let boxx = if laid.is_empty() {
            MBox::empty(BoxKind::Vertical)
        } else {
            self.stack_lines(laid, align, 0.0)?
        };
        Ok(Laid {
            boxx,
            italic: 0.0,
            char_glyph: None,
        })
    }

    // ── Glyph-level constructors ────────────────────────────────────────

    fn resolve_math_char(
        &self,
        ch: char,
        span: Span,
        ctx: LayCtx,
    ) -> Result<(FaceId, u16, char), MathError> {
        let (mapped, chain): (char, &[FaceId]) = match ctx.alphabet {
            Some(font) => alphabet_map(font, ch),
            None if ctx.text_mode => (ch, &[FACE_REGULAR, FACE_ITALIC, FACE_SYMBOLS]),
            None => (ch, default_math_chain(ch)),
        };
        match self.faces.resolve(mapped, chain) {
            Some((face, gid)) => Ok((face, gid, mapped)),
            None => Err(MathError::UnmappedChar { ch: mapped, span }),
        }
    }

    /// LaTeX's `\hbox{.}`: a period of the text face at the size in force,
    /// which the math style does not scale.
    fn text_period(&self, span: Span, ctx: LayCtx) -> Result<MBox, MathError> {
        let text = LayCtx {
            style: StyleCtx::new(Style::Text),
            alphabet: None,
            text_mode: true,
            ..ctx
        };
        Ok(self.char_atom('.', span, text)?.boxx)
    }

    /// A single-character atom.
    fn char_atom(&self, ch: char, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        if ch == crate::commands::NOT_SLASH
            && !ctx.text_mode
            && let Some(laid) = self.not_slash(span, ctx)
        {
            return Ok(laid);
        }
        if ctx.alphabet.is_none() && !ctx.text_mode {
            if let Some(laid) = self.negated_relation(ch, span, ctx)? {
                return Ok(laid);
            }
            if let Some(laid) = self.vereq_relation(ch, span, ctx)? {
                return Ok(laid);
            }
            if let Some(laid) = self.joined_relation(ch, span, ctx)? {
                return Ok(laid);
            }
        }
        let (face, gid, mapped) = match self.resolve_math_char(ch, span, ctx) {
            Ok(hit) => hit,
            Err(err) => {
                // The drawn-symbol mainline (fm-j5t.4, the
                // Checkmark/Exmark drawn-mark precedent): characters no
                // bundled face maps but the engine has a calibrated
                // construction for — the wasysym astronomy/biology
                // symbols ♀ ♂ ♁ — are DRAWN as paths in the same unit
                // box, never silently substituted with a different
                // glyph. Miss-only, exactly like the documented glyph
                // alternates: the moment a face gains the exact
                // codepoint, the authored glyph wins. Everything else
                // keeps the precise UnmappedChar refusal.
                if let Some(d) = crate::drawn::symbol(ch, ctx.size()) {
                    return Ok(Laid {
                        boxx: MBox {
                            kind: BoxKind::Horizontal,
                            width: d.width,
                            height: d.height,
                            depth: d.depth,
                            children: vec![Positioned {
                                dx: 0.0,
                                dy: 0.0,
                                node: MNode::Path {
                                    contours: d.contours,
                                    span,
                                },
                            }],
                        },
                        italic: 0.0,
                        char_glyph: None,
                    });
                }
                return Err(err);
            }
        };
        // TeX's own font: the optically designed 7- and 5-point cuts in
        // scripts, at the same scaled size, and cmr10 for family 0.
        let (face, gid) = self
            .faces
            .tex_face(face, mapped, 10.0 * ctx.size(), ctx.text_mode)
            .unwrap_or((face, gid));
        Ok(self.glyph_atom(face, gid, mapped, span, ctx))
    }

    /// A named AMS symbol selects its authored code, independently of an
    /// enclosing alphabet. A custom roster without AMS retains semantic
    /// Unicode fallback; a present but incomplete AMS face is a precise error.
    fn ams_atom(
        &self,
        ch: char,
        family: crate::node::AmsFamily,
        code: u8,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let base = match family {
            crate::node::AmsFamily::A => crate::faces::FACE_AMS_A_10,
            crate::node::AmsFamily::B => crate::faces::FACE_AMS_B_10,
        };
        if self.faces.font(base).is_none() {
            return self.char_atom(ch, span, ctx);
        }
        let gid = self
            .faces
            .tex_glyph(base, code)
            .ok_or(MathError::UnmappedChar { ch, span })?;
        let (face, gid) = self
            .faces
            .optical(base, crate::faces::tex_code(code), 10.0 * ctx.size())
            .unwrap_or((base, gid));
        Ok(self.glyph_atom(
            face,
            gid,
            ch,
            span,
            LayCtx {
                text_mode: false,
                alphabet: None,
                ..ctx
            },
        ))
    }

    fn glyph_atom(&self, face: FaceId, gid: u16, ch: char, span: Span, ctx: LayCtx) -> Laid {
        let metrics = self.char_metrics(face, gid, ctx.text_points());
        let size = ctx.size();
        Laid {
            boxx: glyph_box(face, gid, ch, span, size, metrics),
            italic: metrics.italic * size,
            char_glyph: Some((face, gid)),
        }
    }

    /// amsmath's `\boxed`, `\fbox{$\displaystyle#1$}`: a fresh formula in
    /// display style at the declared size, even in a script. \fboxsep (3 pt)
    /// and \fboxrule (0.4 pt) are lengths, which neither the math style nor
    /// a size declaration scales.
    fn boxed(&self, body: &Node, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        const SEP: f64 = 0.3;
        const RULE: f64 = 0.04;
        let inner = self
            .clean_box(
                body,
                LayCtx {
                    style: StyleCtx::new(Style::Display),
                    alphabet: None,
                    text_mode: false,
                    align_rows: false,
                    ..ctx
                },
            )?
            .boxx;
        let (height, depth) = (inner.height, inner.depth);
        let width = inner.width + 2.0 * (SEP + RULE);
        let side = height + depth + 2.0 * SEP;
        let rule = |width: f64, height: f64| MNode::Rule {
            width,
            height,
            span,
        };
        // \fbox's emission order: the top rule, the left rule, the body, the
        // right rule and the bottom rule; the top and bottom rules span the
        // corners.
        let children = vec![
            Positioned {
                dx: 0.0,
                dy: height + SEP,
                node: rule(width, RULE),
            },
            Positioned {
                dx: 0.0,
                dy: -(depth + SEP),
                node: rule(RULE, side),
            },
            Positioned {
                dx: RULE + SEP,
                dy: 0.0,
                node: MNode::Box(inner),
            },
            Positioned {
                dx: width - RULE,
                dy: -(depth + SEP),
                node: rule(RULE, side),
            },
            Positioned {
                dx: 0.0,
                dy: -(depth + SEP + RULE),
                node: rule(width, RULE),
            },
        ];
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width,
                height: height + SEP + RULE,
                depth: depth + SEP + RULE,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// Draw a single filled arrow from the lower left through the body to
    /// the target. A single contour also works under an even-odd fill rule.
    /// Reserve the real ink of both arguments, including negative skips and
    /// the arrowhead, before returning the box to its surrounding formula.
    fn cancel_to(
        &self,
        target: &Node,
        body: &Node,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let fresh = LayCtx {
            style: StyleCtx::new(ctx.style.style),
            alphabet: None,
            align_rows: false,
            ..ctx
        };
        let inner = crate::display::enclose(self, self.formula_box(body, fresh)?)?;
        let label =
            crate::display::enclose(self, self.formula_box(target, fresh.map(StyleCtx::sup))?)?;
        let size = ctx.size();
        let pad = 0.14 * size;
        let tail = (pad, -inner.depth - pad);
        let tip = (inner.width + 3.0 * pad, inner.height + pad);
        let (dx, dy) = (tip.0 - tail.0, tip.1 - tail.1);
        let length = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / length, dy / length);
        let along = |distance: f64, offset: f64| {
            (
                tail.0 + ux * distance - uy * offset,
                tail.1 + uy * distance + ux * offset,
            )
        };
        let neck = length - (0.24 * size).min(length * 0.45);
        let pen = 0.02 * size;
        let wing = 0.09 * size;
        let arrow = crate::mbox::PathContour {
            start: along(0.0, -pen),
            segments: [
                along(neck, -pen),
                along(neck, -wing),
                tip,
                along(neck, wing),
                along(neck, pen),
                along(0.0, pen),
            ]
            .into_iter()
            .map(|to| crate::mbox::PathSeg::Line { to })
            .collect(),
        };
        let label_x = tip.0 + pad;
        let label_y = tip.1 + label.depth;
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: label_x + label.width,
                height: (label_y + label.height).max(tip.1 + wing),
                depth: -tail.1 + wing,
                children: vec![
                    Positioned {
                        dx: 2.0 * pad,
                        dy: 0.0,
                        node: MNode::Box(inner),
                    },
                    Positioned {
                        dx: 0.0,
                        dy: 0.0,
                        node: MNode::Path {
                            contours: vec![arrow],
                            span,
                        },
                    },
                    Positioned {
                        dx: label_x,
                        dy: label_y,
                        node: MNode::Box(label),
                    },
                ],
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// Size both script columns against the same operator. A zero-width
    /// nucleus with its measured ascent and descent supplies the rule-18
    /// drops, without cloning the operator or drawing a phantom copy.
    fn side_set(
        &self,
        left: Option<&Node>,
        right: Option<&Node>,
        operator: &Node,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        self.side_set_with_center(left, right, operator, ctx)
            .map(|(laid, _)| laid)
    }

    /// Lay out `\sideset` and return both the composite box and the
    /// horizontal center of the operator inside it, so display limits center
    /// over the operator rather than over asymmetric side scripts.
    fn side_set_with_center(
        &self,
        left: Option<&Node>,
        right: Option<&Node>,
        operator: &Node,
        ctx: LayCtx,
    ) -> Result<(Laid, f64), MathError> {
        let op = crate::display::enclose(self, self.formula_box(operator, ctx)?)?;
        let op_width = op.width;
        let mut columns = Vec::with_capacity(3);
        let left_width = if let Some(side) = left {
            let col = self.side_column(side, &op, true, ctx)?;
            let width = col.width;
            columns.push(col);
            width
        } else {
            0.0
        };
        let right = right
            .map(|side| self.side_column(side, &op, false, ctx))
            .transpose()?;
        columns.push(op);
        columns.extend(right);
        Ok((
            Laid {
                boxx: hcat(columns),
                italic: 0.0,
                char_glyph: None,
            },
            left_width + op_width / 2.0,
        ))
    }

    fn side_column(
        &self,
        side: &Node,
        op: &MBox,
        left: bool,
        ctx: LayCtx,
    ) -> Result<MBox, MathError> {
        let NodeKind::Scripts {
            base: None,
            sub,
            sup,
            primes,
        } = &side.kind
        else {
            return Err(MathError::Malformed {
                what: "invalid \\sideset scripts".to_owned(),
                at: side.span.start,
            });
        };
        let base = Laid {
            boxx: MBox {
                height: op.height,
                depth: op.depth,
                ..kern_box(0.0)
            },
            italic: 0.0,
            char_glyph: None,
        };
        let mut column = self
            .attach_scripts(
                base,
                false,
                sub.as_deref(),
                sup.as_deref(),
                primes,
                ctx,
                true,
            )?
            .boxx;
        // The advance from rule 18 includes script space on the right.
        // Align each pre-script against the operator, retaining that gap;
        // post-scripts keep the same clearance from the operator and retain
        // trailing script space so immediately adjacent delimiters cannot clip.
        let gap = self.consts_at(&ctx).script_space;
        for child in column.children.iter_mut().skip(1) {
            if let MNode::Box(script) = &child.node {
                child.dx = if left {
                    column.width - script.width
                } else {
                    gap
                };
            }
        }
        if !left {
            column.width += gap;
        }
        Ok(column)
    }

    /// The cancel package's `\cancel`, `\bcancel` and `\xcancel` (cancel.sty
    /// v2.2's `\@cancel` and `\@can@slash`). The body is its own formula in
    /// the style in force (`\mathpalette`). Each stroke is a picture-mode
    /// `\line` whose box [`cancel_line`] sizes, centred on the body and kept
    /// out of its width (`\hidewidth`). Both rows of the `\ooalign` are
    /// `\vcenter`ed in fresh text-style formulas, so the text axis applies
    /// at every style. The overlay keeps the stroke row's height and the body
    /// row's depth, and is raised back by the body's height less its centred
    /// height, which returns the body to its own baseline. The line font
    /// draws each line corner to corner of its box with a 0.4 pt round pen.
    fn cancel(
        &self,
        body: &Node,
        kind: CancelKind,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        const PT: f64 = 0.1;
        // A fresh formula: the style in force, uncramped, no alphabet.
        let fresh = LayCtx {
            style: StyleCtx::new(ctx.style.style),
            alphabet: None,
            align_rows: false,
            ..ctx
        };
        let inner = self.formula_box(body, fresh)?;
        let (width, h, d) = (inner.width, inner.height, inner.depth);
        let text = ctx.map(|_| StyleCtx::new(Style::Text));
        let axis = self.consts_at(&text).axis_height * text.size();
        let (run, rise) = cancel_line(width, h + d);
        let raise = h - ((h + d) / 2.0 + axis);
        let (x0, x1) = ((width - run) / 2.0, (width + run) / 2.0);
        let (y0, y1) = (axis - rise / 2.0 + raise, axis + rise / 2.0 + raise);
        let lines: &[crate::drawn::Segment] = match kind {
            CancelKind::Rising => &[((x0, y0), (x1, y1))],
            CancelKind::Falling => &[((x0, y1), (x1, y0))],
            CancelKind::Cross => &[((x0, y0), (x1, y1)), ((x0, y1), (x1, y0))],
        };
        // TeX emits the strokes' row before the body's.
        let children = vec![
            Positioned {
                dx: 0.0,
                dy: 0.0,
                node: MNode::Path {
                    contours: crate::drawn::strokes(lines, 0.2 * PT),
                    span,
                },
            },
            Positioned {
                dx: 0.0,
                dy: 0.0,
                node: MNode::Box(inner),
            },
        ];
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width,
                height: (rise / 2.0 + axis).max(0.0) + raise,
                depth: ((h + d) / 2.0 - axis).max(0.0) - raise,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// The kernel's logos, set as LaTeX sets them in Computer Modern (TeX's
    /// `\showbox`): `\TeX` is `T\kern-.1667em\lower.5ex\hbox{E}\kern-.125em X`,
    /// and `\LaTeX` is `L\kern-.36em`, then an A in the script size (cmr7)
    /// whose top is level with the T's, `\kern-.15em` and `\TeX`. The letters
    /// are cmr10's and cmr7's with their TFM metrics; ems and exes are
    /// cmr10's at the size in force. Each letter is its own glyph, as in the
    /// Reference's DVI.
    fn logo(&self, kind: LogoKind, span: Span, ctx: LayCtx) -> Result<Laid, MathError> {
        let size = ctx.size();
        let quad = crate::tfm::CMR10.param(6) * size;
        let ex = crate::tfm::CMR10.param(5) * size;
        let glyph = |face: FaceId, ch: char, scale: f64| -> Result<MBox, MathError> {
            let gid = u8::try_from(ch)
                .ok()
                .and_then(|code| self.faces.tex_glyph(face, code))
                .ok_or(MathError::UnmappedChar { ch, span })?;
            let metrics = self.char_metrics(face, gid, None);
            Ok(glyph_box(face, gid, ch, span, scale, metrics))
        };
        let tee = glyph(FACE_ROMAN_10, 'T', size)?;
        let mut children = Vec::new();
        let (mut pen, mut height, mut depth) = (0.0_f64, 0.0_f64, 0.0_f64);
        let mut put = |boxx: MBox, dy: f64, kern_after: f64| {
            height = height.max(boxx.height + dy);
            depth = depth.max(boxx.depth - dy);
            let advance = boxx.width;
            children.push(Positioned {
                dx: pen,
                dy,
                node: MNode::Box(boxx),
            });
            pen += advance + kern_after;
        };
        if kind == LogoKind::LaTeX {
            put(glyph(FACE_ROMAN_10, 'L', size)?, 0.0, -0.36 * quad);
            let small = glyph(FACE_ROMAN_7, 'A', 0.7 * size)?;
            let raise = tee.height - small.height;
            put(small, raise, -0.15 * quad);
        }
        put(tee, 0.0, -0.1667 * quad);
        put(glyph(FACE_ROMAN_10, 'E', size)?, -0.5 * ex, -0.125 * quad);
        put(glyph(FACE_ROMAN_10, 'X', size)?, 0.0, 0.0);
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: pen,
                height,
                depth,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// `\not` as its own atom: plain TeX's `\mathchar"3236`, cmsy's negation
    /// slash (code 0x36), a relation of zero width. A relation after it
    /// follows with no space between them (Rel–Rel), so the slash overprints
    /// it from its origin, as `\not\subset` and `\not<` set in TeX. `None`
    /// when the roster has no CM math symbols face.
    fn not_slash(&self, span: Span, ctx: LayCtx) -> Option<Laid> {
        let gid = self.faces.tex_glyph(FACE_MATH_SYMBOLS, 0x36)?;
        let (face, gid) = self
            .faces
            .optical(
                FACE_MATH_SYMBOLS,
                crate::faces::tex_code(0x36),
                10.0 * ctx.size(),
            )
            .unwrap_or((FACE_MATH_SYMBOLS, gid));
        let metrics = self.char_metrics(face, gid, ctx.text_points());
        Some(Laid {
            boxx: glyph_box(
                face,
                gid,
                crate::commands::NOT_SLASH,
                span,
                ctx.size(),
                metrics,
            ),
            italic: 0.0,
            char_glyph: Some((face, gid)),
        })
    }

    /// Plain TeX's `\not`: cmsy's zero-width negation slash (code 0x36)
    /// shipped before the relation it overprints, so the box is the
    /// relation's. `\neq` is `\not=` and `\not\equiv` likewise sets the
    /// slash at the relation's origin; `\notin` centres it on the `∈`, as
    /// LaTeX's `\c@ncel` does. `None` for other characters, or when the
    /// roster has no CM math symbols face (the precomposed glyph then
    /// resolves through the fallback faces as before).
    fn negated_relation(
        &self,
        ch: char,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Option<Laid>, MathError> {
        let (base, centred) = match ch {
            '≠' => ('=', false),
            '≢' => ('≡', false),
            '∉' => ('∈', true),
            _ => return Ok(None),
        };
        let Some(gid) = self.faces.tex_glyph(FACE_MATH_SYMBOLS, 0x36) else {
            return Ok(None);
        };
        let (face, gid) = self
            .faces
            .optical(
                FACE_MATH_SYMBOLS,
                crate::faces::tex_code(0x36),
                10.0 * ctx.size(),
            )
            .unwrap_or((FACE_MATH_SYMBOLS, gid));
        let relation = self.char_atom(base, span, ctx)?;
        let size = ctx.size();
        let slash = self.char_metrics(face, gid, ctx.text_points());
        let dx = match (
            centred,
            self.faces.font(face).and_then(|f| f.glyph_bbox(gid)),
        ) {
            (true, Some(bbox)) => {
                let upm = self
                    .faces
                    .font(face)
                    .map_or(1000.0, |f| f64::from(f.units_per_em.max(1)));
                relation.boxx.width / 2.0 - f64::from(bbox[0] + bbox[2]) / 2.0 / upm * size
            }
            _ => 0.0,
        };
        let mut boxx = relation.boxx;
        boxx.height = boxx.height.max(slash.height * size);
        boxx.depth = boxx.depth.max(slash.depth * size);
        let inner = std::mem::take(&mut boxx.children);
        boxx.children = vec![Positioned {
            dx,
            dy: 0.0,
            node: MNode::Glyph {
                face,
                gid,
                ch,
                size,
                span,
            },
        }];
        boxx.children.extend(inner);
        Ok(Some(Laid {
            boxx,
            italic: relation.italic,
            char_glyph: None,
        }))
    }

    /// LaTeX's `\cong`, `\mathrel{\mathpalette\@vereq\sim}`, where
    /// `\@vereq#1#2` is `\lower.5\p@\vbox{\lineskiplimit\maxdimen
    /// \lineskip-.5\p@\ialign{$\m@th#1\hfil##\hfil$\crcr#2\crcr=\crcr}}`:
    /// cmsy's `∼` over cmr's `=` in the current style, each centred in the
    /// wider one's width. The rows are hboxes, so their depths floor at
    /// zero; they sit 0.5 pt closer than touching, and the stack is lowered
    /// 0.5 pt. Points do not scale with the math style. Two glyphs, as the
    /// Reference's SVG has them. `None` for every other character.
    fn vereq_relation(&self, ch: char, span: Span, ctx: LayCtx) -> Result<Option<Laid>, MathError> {
        if ch != '≅' {
            return Ok(None);
        }
        let top = self.char_atom('∼', span, ctx)?.boxx;
        let bottom = self.char_atom('=', span, ctx)?.boxx;
        let width = top.width.max(bottom.width);
        // \lineskip-.5\p@ and \lower.5\p@, in 10 pt ems.
        let (lineskip, lower) = (-0.05, 0.05);
        let top_dy = bottom.height.max(0.0) + lineskip + top.depth.max(0.0) - lower;
        let boxx = MBox {
            kind: BoxKind::Horizontal,
            width,
            height: top.height.max(0.0) + top_dy,
            depth: bottom.depth.max(0.0) + lower,
            // Top to bottom, the vbox's emission order.
            children: vec![
                Positioned {
                    dx: (width - top.width) / 2.0,
                    dy: top_dy,
                    node: MNode::Box(top),
                },
                Positioned {
                    dx: (width - bottom.width) / 2.0,
                    dy: -lower,
                    node: MNode::Box(bottom),
                },
            ],
        };
        Ok(Some(Laid {
            boxx,
            italic: 0.0,
            char_glyph: None,
        }))
    }

    /// The arrows fontmath.ltx and amsmath build from shorter relations:
    /// `\longrightarrow` is `\relbar\joinrel\rightarrow`, `\Longrightarrow`
    /// is `\Relbar\joinrel\Rightarrow`, `\mapsto` is `\mapstochar\rightarrow`
    /// and `\hookrightarrow` is `\lhook\joinrel\rightarrow`, with
    /// `\joinrel` = `\mathrel{\mkern-3mu}`, `\relbar` = `\mathrel{\smash-}`
    /// and `\Relbar` = `\mathrel=`. Relations abut one another, so the
    /// pieces sit side by side as one relation, each glyph TeX's own, and
    /// the box is the hlist's: its height the tallest piece's, its depth
    /// floored at zero. `None` for every other character, and when the roster
    /// lacks the CM math faces whose codes `\mapstochar` and the hooks are.
    fn joined_relation(
        &self,
        ch: char,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Option<Laid>, MathError> {
        /// One relation of a joined arrow.
        #[derive(Clone, Copy)]
        enum Piece {
            /// A character, as its own atom sets it.
            Char(char),
            /// `\relbar`: the minus, smashed to no height or depth.
            Bar,
            /// `\joinrel`'s -3 mu.
            Join,
            /// A TFM code of a CM math face: cmsy's `\mapstochar`, cmmi's
            /// `\lhook` and `\rhook`.
            Code(FaceId, u8),
        }
        use Piece::{Bar, Char, Code, Join};
        const MAPSTOCHAR: Piece = Code(FACE_MATH_SYMBOLS, 0x37);
        let pieces: &[Piece] = match ch {
            '⟶' => &[Bar, Join, Char('→')],
            '⟵' => &[Char('←'), Join, Bar],
            '⟷' => &[Char('←'), Join, Char('→')],
            '⟹' => &[Char('='), Join, Char('⇒')],
            '⟸' => &[Char('⇐'), Join, Char('=')],
            '⟺' => &[Char('⇐'), Join, Char('⇒')],
            '↦' => &[MAPSTOCHAR, Char('→')],
            '⟼' => &[MAPSTOCHAR, Bar, Join, Char('→')],
            '↪' => &[Code(FACE_MATH_ITALIC, 0x2C), Join, Char('→')],
            '↩' => &[Char('←'), Join, Code(FACE_MATH_ITALIC, 0x2D)],
            _ => return Ok(None),
        };
        if self.faces.tex_glyph(FACE_MATH_SYMBOLS, 0x37).is_none()
            || self.faces.tex_glyph(FACE_MATH_ITALIC, 0x2C).is_none()
        {
            return Ok(None);
        }
        let size = ctx.size();
        let mut boxes = Vec::with_capacity(pieces.len());
        for &piece in pieces {
            boxes.push(match piece {
                Char(c) => self.char_atom(c, span, ctx)?.boxx,
                Bar => MBox {
                    height: 0.0,
                    depth: 0.0,
                    ..self.char_atom('−', span, ctx)?.boxx
                },
                // \mkern's mu, as for the mu glue (§716).
                Join => kern_box(-3.0 / 18.0 * self.consts_at(&ctx).quad * size),
                Code(face, code) => {
                    let Some(gid) = self.faces.tex_glyph(face, code) else {
                        return Ok(None);
                    };
                    let (face, gid) = self
                        .faces
                        .optical(face, crate::faces::tex_code(code), 10.0 * ctx.size())
                        .unwrap_or((face, gid));
                    let metrics = self.char_metrics(face, gid, ctx.text_points());
                    glyph_box(face, gid, ch, span, size, metrics)
                }
            });
        }
        Ok(Some(Laid {
            boxx: hcat(boxes),
            italic: 0.0,
            char_glyph: None,
        }))
    }

    /// A big-operator glyph, axis-centered. Where cmex10 has the operator the
    /// glyph is cmex's own text or display character, at its designed size,
    /// and the box is TeX's: the TFM width and italic correction of that
    /// variant ([`tex_op_frame`]). An operator cmex lacks resolves through
    /// the fallback faces, display-scaled by `scale`, with its ink centered
    /// on cmex's frame where one exists.
    fn op_glyph(&self, ch: char, span: Span, ctx: LayCtx, scale: f64) -> Result<Laid, MathError> {
        let display = ctx.style.style == Style::Display;
        let extension = FaceSet::extension_face(10.0 * ctx.size());
        let cmex = big_op_codes(ch).and_then(|(text, shown)| {
            self.faces
                .tex_glyph(extension, if display { shown } else { text })
        });
        let (face, gid, mapped, scale) = match cmex {
            Some(gid) => (extension, gid, ch, 1.0),
            None => {
                let (face, gid, mapped) = self.resolve_math_char(ch, span, ctx)?;
                (face, gid, mapped, scale)
            }
        };
        let metrics = self.char_metrics(face, gid, ctx.text_points());
        let size = ctx.size() * scale;
        let gh = metrics.height * size;
        let gd = metrics.depth * size;
        let axis = self.consts_at(&ctx).axis_height * ctx.size();
        // Center the ink on the math axis.
        let dy = axis - (gh - gd) / 2.0;
        let ink = self.faces.font(face).and_then(|font| {
            let upm = f64::from(font.units_per_em.max(1));
            font.glyph_bbox(gid).map(|bbox| {
                (
                    f64::from(bbox[0]) / upm * size,
                    f64::from(bbox[2]) / upm * size,
                )
            })
        });
        let em = ctx.size();
        let (width, italic, dx) = match (tex_op_frame(ch, display), ink) {
            _ if face == extension && extension != FACE_MATH_EXTENSION => {
                (metrics.advance * em, metrics.italic * em, 0.0)
            }
            (Some((width, italic, x0, x1)), Some((g0, g1))) => (
                width * em,
                italic * em,
                (x0 + x1) / 2.0 * em - (g0 + g1) / 2.0,
            ),
            _ => (metrics.advance * size, metrics.italic * size, 0.0),
        };
        let boxx = MBox {
            kind: BoxKind::Horizontal,
            width,
            height: gh + dy,
            depth: (gd - dy).max(0.0),
            children: vec![Positioned {
                dx,
                dy,
                node: MNode::Glyph {
                    face,
                    gid,
                    ch: mapped,
                    size,
                    span,
                },
            }],
        };
        Ok(Laid {
            boxx,
            italic,
            char_glyph: None,
        })
    }

    /// amsmath's `\iint`, `\iiint` and `\iiiint` (`\MultiIntegral`,
    /// amsmath.sty): `count` of cmex's `\intop` side by side, each after the
    /// first drawn back by `\intkern@` (−6 mu, a further −3 mu in display
    /// style) past the thin space TeX sets between adjacent Op atoms. The
    /// scripts belong to the last `\intop`, so its italic correction is the
    /// atom's. With limits active amsmath makes the row one `\mathop` opened
    /// by 7 mu (9 in display style), which a kern before the atom takes back
    /// ([`Self::multi_integral_kern`]); that nucleus is a list, so the limits
    /// centre over the whole row and it has no italic correction.
    ///
    /// The row is one drawn construct of the `\intop` outlines, not a glyph
    /// per `\intop`: the Reference's preamble sets `\iint` as wasysym's one
    /// character, so a consumer that counts or indexes the formula's parts
    /// (manim's `Tex(...)[0]`) finds the integral as one part there too.
    fn multi_integral(
        &self,
        count: u8,
        limits: bool,
        span: Span,
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let one = self.op_glyph('∫', span, ctx, 1.0)?;
        let display = ctx.style.style == Style::Display;
        let mu = self.consts_at(&ctx).quad * ctx.size() / 18.0;
        let thin = f64::from(spacing_in_style(AtomClass::Op, AtomClass::Op, ctx.style.style).mu());
        let gap = (thin - 6.0 - if display { 3.0 } else { 0.0 }) * mu;
        let lead = if limits {
            multi_integral_lead(display) * mu
        } else {
            0.0
        };
        let lone = one.boxx.width + one.italic;
        let unmapped = MathError::UnmappedChar { ch: '∫', span };
        let Some(Positioned {
            dx: glyph_dx,
            dy: glyph_dy,
            node: MNode::Glyph {
                face, gid, size, ..
            },
        }) = one.boxx.children.first()
        else {
            return Err(unmapped);
        };
        let font = self.faces.font(*face).ok_or(unmapped.clone())?;
        let outline = font.glyph_outline(*gid).map_err(|_| unmapped)?;
        let scale = *size / f64::from(font.units_per_em.max(1));
        let mut contours = Vec::with_capacity(usize::from(count) * outline.contours.len());
        for i in 0..count {
            let x0 = lead + f64::from(i) * (lone + gap) + *glyph_dx;
            let at = |p: fmd_font::outline::Point| (x0 + p.x * scale, *glyph_dy + p.y * scale);
            contours.extend(outline.contours.iter().map(|contour| {
                PathContour {
                    start: at(contour.start),
                    segments: contour
                        .segments
                        .iter()
                        .map(|seg| match seg {
                            fmd_font::outline::Segment::Line { to } => {
                                PathSeg::Line { to: at(*to) }
                            }
                            fmd_font::outline::Segment::Quad { ctrl, to } => PathSeg::Quad {
                                ctrl: at(*ctrl),
                                to: at(*to),
                            },
                        })
                        .collect(),
                }
            }));
        }
        let children = vec![Positioned {
            dx: 0.0,
            dy: 0.0,
            node: MNode::Path { contours, span },
        }];
        let full = lead + f64::from(count) * lone + f64::from(count - 1) * gap;
        let (width, italic) = if limits {
            (full, 0.0)
        } else {
            (full - one.italic, one.italic)
        };
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width,
                height: one.boxx.height,
                depth: one.boxx.depth,
                children,
            },
            italic,
            char_glyph: None,
        })
    }

    /// The kern amsmath's `\ints@b` sets before a multiple integral whose
    /// limits are active (−7 mu, −9 mu in display style), taking back the
    /// space that opens its `\mathop`. `None` for every other atom.
    fn multi_integral_kern(&self, node: &Node, ctx: LayCtx) -> Option<f64> {
        let op = match &node.kind {
            NodeKind::Scripts {
                base: Some(base), ..
            } => base.as_ref(),
            _ => node,
        };
        let NodeKind::BigOp { ch, .. } = op.kind else {
            return None;
        };
        multi_integral_count(ch)?;
        if !self.limits_active(op, ctx) {
            return None;
        }
        let display = ctx.style.style == Style::Display;
        Some(multi_integral_lead(display) * self.consts_at(&ctx).quad * ctx.size() / 18.0)
    }

    /// A run of text glyphs from one preferred face (operator names, text
    /// runs), with kerning and interword spaces. `char_spans` carries one
    /// source span per character when the run has exact provenance (text
    /// runs); operator names fall back to the command's span, which is the
    /// documented synthetic-span policy.
    fn word_box(
        &self,
        text: &str,
        span: Span,
        char_spans: Option<&[Span]>,
        ctx: LayCtx,
        prefer: FaceId,
        text_run: bool,
    ) -> Result<Laid, MathError> {
        let size = ctx.size();
        let mut children = Vec::new();
        let mut x = 0.0_f64;
        let mut height = 0.0_f64;
        let mut depth = 0.0_f64;
        let mut prev: Option<(FaceId, u16)> = None;
        let mut last_italic = 0.0;
        for (i, ch) in text.chars().enumerate() {
            let ch_span = char_spans
                .and_then(|spans| spans.get(i))
                .copied()
                .unwrap_or(span);
            if ch == ' ' {
                x += self.space_width(ctx);
                prev = None;
                continue;
            }
            if ch == '\u{2009}' {
                x += self.space_glue(SpaceKind::Thin, ctx).natural;
                prev = None;
                continue;
            }
            let chain = [prefer, FACE_REGULAR, FACE_SYMBOLS];
            let mapped = match ctx.alphabet {
                Some(font) => alphabet_map(font, ch).0,
                None => ch,
            };
            let Some((face, gid)) = self.faces.resolve(mapped, &chain) else {
                return Err(MathError::UnmappedChar {
                    ch: mapped,
                    span: ch_span,
                });
            };
            // An operator name is family 0 (cmr10); a text run keeps the
            // text face.
            let (face, gid) = self
                .faces
                .tex_face(face, mapped, 10.0 * size, ctx.text_mode || text_run)
                .unwrap_or((face, gid));
            if let Some((pf, pg)) = prev
                && pf == face
            {
                x += self.pair_kern(face, pg, gid, ctx) * size;
            }
            let m = self.char_metrics(face, gid, ctx.text_points());
            children.push(Positioned {
                dx: x,
                dy: 0.0,
                node: MNode::Glyph {
                    face,
                    gid,
                    ch: mapped,
                    size,
                    span: ch_span,
                },
            });
            x += m.advance * size;
            height = height.max(m.height * size);
            depth = depth.max(m.depth * size);
            last_italic = m.italic * size;
            prev = Some((face, gid));
        }
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: x,
                height,
                depth,
                children,
            },
            italic: last_italic,
            char_glyph: None,
        })
    }

    #[inline(always)]
    fn metrics_of(&self, face: FaceId, gid: u16) -> GlyphMetrics {
        // Hot path: one uncontended read lock + two Vec reads. Misses and the
        // table decodes live out of line in `metrics_of_miss` so the
        // inlined body at every glyph site stays as small as the
        // unmemoized call it replaced.
        if let Some(hit) = self
            .glyph_memo
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(face.0)
            .and_then(|per_face| per_face.get(usize::from(gid)))
            .and_then(|slot| *slot)
        {
            return hit;
        }
        self.metrics_of_miss(face, gid)
    }

    fn metrics_of_miss(&self, face: FaceId, gid: u16) -> GlyphMetrics {
        let Some(font) = self.faces.font(face) else {
            // A face outside the roster can never be memoized under a
            // bounded index; the default is its constant result.
            return GlyphMetrics::default();
        };
        let m = glyph_metrics(font, gid);
        // Every slot holds a constant, so a poisoned memo is still valid.
        let mut memo = self
            .glyph_memo
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if memo.len() <= face.0 {
            memo.resize(face.0 + 1, Vec::new());
        }
        let per_face = &mut memo[face.0];
        if per_face.len() <= usize::from(gid) {
            per_face.resize(usize::from(gid) + 1, None);
        }
        per_face[usize::from(gid)] = Some(m);
        m
    }

    /// A glyph's box in ems of its size. Bundled upright text takes EC
    /// metrics at its actual point size; math keeps its own TFM. Heights
    /// and depths are floored at zero (tex.web §653). Other glyphs retain
    /// their outline metrics.
    fn char_metrics(&self, face: FaceId, gid: u16, text_points: Option<f64>) -> GlyphMetrics {
        let tfm = match text_points {
            Some(points) => self.faces.text_tfm(face, gid, points),
            None => self.faces.tfm(face, gid),
        };
        if let Some(tex) = tfm.and_then(|(font, code)| font.char(code)) {
            return GlyphMetrics {
                advance: tex.width,
                height: tex.height.max(0.0),
                depth: tex.depth.max(0.0),
                italic: tex.italic,
            };
        }
        self.metrics_of(face, gid)
    }

    /// A pair kern from the active text or math TFM; other faces keep
    /// their own kerning. Ligature instructions never become substitutions.
    fn pair_kern(&self, face: FaceId, left: u16, right: u16, ctx: LayCtx) -> f64 {
        let text_points = ctx.text_points();
        // The font control covers every text family, including custom
        // faces without a bundled TFM. Math-family kerns stay active.
        if text_points.is_some() && !ctx.text_kerns {
            return 0.0;
        }
        let (left_tfm, right_tfm) = match text_points {
            Some(points) => (
                self.faces.text_tfm(face, left, points),
                self.faces.text_tfm(face, right, points),
            ),
            None => (self.faces.tfm(face, left), self.faces.tfm(face, right)),
        };
        if let (Some((font, l)), Some((_, r))) = (left_tfm, right_tfm) {
            return font.kern(l, r).unwrap_or(0.0);
        }
        self.faces
            .font(face)
            .map_or(0.0, |font| kern_em(font, left, right))
    }

    /// Whether `face`'s font has a nonzero interword space, which makes an
    /// Ord character followed by another of its font TeX's math_text_char
    /// and drops its italic correction (tex.web §752, §755). cmmi, cmsy and
    /// cmex have none; cmr and the text faces do. Without TeX's metrics the
    /// CM text italic stands in for cmmi.
    fn spaced_face(&self, face: FaceId) -> bool {
        match self.faces.tfm_font(face) {
            Some(font) => font.space != 0.0,
            None => face != FACE_ITALIC || self.faces.tfm_font(FACE_MATH_ITALIC).is_some(),
        }
    }

    /// Rule 12's skew (tex.web §738, §741): over a single character, its
    /// kern with its font's skewchar; over anything else, none. A character
    /// without TeX's metrics is skewed by half its measured italic
    /// correction.
    fn accent_skew(&self, base: &Laid, ctx: LayCtx) -> f64 {
        let Some((face, gid)) = base.char_glyph else {
            return 0.0;
        };
        match self.faces.tfm(face, gid) {
            Some((font, code)) if !ctx.text_mode => font.skew(code) * ctx.size(),
            _ => base.italic / 2.0,
        }
    }

    /// One word of a text run, as an atom: its glyphs, kerned, in the
    /// colour in force.
    fn text_word(
        &self,
        word: &str,
        spans: Option<&[Span]>,
        run_span: Span,
        class: AtomClass,
        ctx: LayCtx,
    ) -> Result<LineItem, MathError> {
        let span = match spans.and_then(|spans| spans.first().zip(spans.last())) {
            Some((first, last)) => first.union(*last),
            None => run_span,
        };
        let mut laid = self.word_box(word, span, spans, ctx, text_face(ctx), true)?;
        if let Some(color) = ctx.color {
            laid.boxx = colored_box(color, laid.boxx);
        }
        Ok(LineItem::Atom { laid, class })
    }

    /// TeX's interword glue after a space factor (tex.web §1044): from 2000
    /// the font's extra space widens it (after a sentence's end, `.` `?`
    /// `!`, and after `:`); the stretch grows and the shrink falls with the
    /// factor. Bundled upright text uses its EC optical cut's fontdimens.
    fn interword_glue(&self, ctx: LayCtx, space_factor: u16) -> GlueSpec {
        let font = self.interword_font(ctx);
        let size = ctx.size();
        let factor = f64::from(space_factor) / 1000.0;
        let extra = if space_factor >= 2000 {
            font.param(7) * size
        } else {
            0.0
        };
        GlueSpec {
            natural: self.space_width(ctx) + extra,
            stretch: font.param(3) * size * factor,
            shrink: font.param(4) * size / factor,
            breakable: true,
        }
    }

    /// The active text font's fontdimen 2, scaled to the current size.
    fn space_width(&self, ctx: LayCtx) -> f64 {
        self.interword_font(ctx).space * ctx.text_size()
    }

    fn interword_font(&self, ctx: LayCtx) -> &'static crate::tfm::TfmFont {
        let face = if ctx.text_mode {
            text_face(ctx)
        } else {
            FACE_REGULAR
        };
        self.faces
            .text_font(face, 10.0 * ctx.text_size())
            .unwrap_or(&crate::tfm::CMR10)
    }

    // ── The Appendix-G constructions ────────────────────────────────────

    /// Rule 18: sub/superscripts (and primes, which are superscript
    /// material), including the simultaneous-scripts clash rules and the
    /// italic-correction shift of the superscript.
    #[allow(clippy::too_many_lines)]
    fn scripts(
        &self,
        base: Option<&Node>,
        sub: Option<&Node>,
        sup: Option<&Node>,
        primes: &[Span],
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        // Big operators with active limits route to rule 13a instead.
        if let Some(base_node) = base
            && self.limits_active(base_node, ctx)
        {
            let (base_laid, op_center) = match &base_node.kind {
                NodeKind::SideSet {
                    left,
                    right,
                    operator,
                } => {
                    let (laid, center) = self.side_set_with_center(
                        left.as_deref(),
                        right.as_deref(),
                        operator,
                        ctx,
                    )?;
                    (laid, Some(center))
                }
                _ => (self.lay_node(base_node, ctx)?, None),
            };
            let upper = if primes.is_empty() {
                sup.map(|n| self.formula_box(n, ctx.map(StyleCtx::sup)))
                    .transpose()?
            } else {
                Some(self.prime_run(primes, ctx)?)
            };
            let lower = sub
                .map(|n| self.clean_box(n, ctx.map(StyleCtx::sub)))
                .transpose()?
                .map(|l| l.boxx);
            let boxx = match op_center {
                Some(center) => {
                    self.with_limits_at_center(base_laid.boxx, center, upper, lower, ctx)
                }
                None => self.with_limits(base_laid.boxx, upper, lower, ctx, base_laid.italic),
            };
            return Ok(Laid {
                boxx,
                italic: 0.0,
                char_glyph: None,
            });
        }
        let base_laid = match base {
            Some(node) => self.lay_node(node, ctx)?,
            None => Laid {
                boxx: kern_box(0.0),
                italic: 0.0,
                char_glyph: None,
            },
        };
        // Rule 12 moves a character accent's scripts onto its nucleus
        // before packing the accent (tex.web §§738–742). In particular,
        // rule 18 must see the character, not the taller accent box, and
        // a subscript suppresses the character's italic correction as
        // usual. Keep the accent's existing position over the character.
        if let Some(nucleus) = base.and_then(character_accent_nucleus)
            && self.lay_node(nucleus, ctx)?.char_glyph.is_some()
        {
            let mut scripted = self.scripts(Some(nucleus), sub, sup, primes, ctx)?;
            scripted.boxx.height = scripted.boxx.height.max(base_laid.boxx.height);
            scripted.boxx.depth = scripted.boxx.depth.max(base_laid.boxx.depth);
            scripted.boxx.children[0].node = MNode::Box(base_laid.boxx);
            return Ok(scripted);
        }
        let base_is_char = base_laid.char_glyph.is_some() || base.is_none();
        self.attach_scripts(base_laid, base_is_char, sub, sup, primes, ctx, false)
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn attach_scripts(
        &self,
        base_laid: Laid,
        base_is_char: bool,
        sub: Option<&Node>,
        sup: Option<&Node>,
        primes: &[Span],
        ctx: LayCtx,
        enclose_ink: bool,
    ) -> Result<Laid, MathError> {
        let size = ctx.size();
        let c = &self.consts_at(&ctx);
        let delta = base_laid.italic;
        // Rule 18a: baseline drops from the base's extremes (zero for
        // single characters), read from the symbol font of the size the
        // scripts are set at, t (tex.web §756).
        let (u, v) = if base_is_char {
            (0.0, 0.0)
        } else {
            let t = ctx.style.style.sup();
            let t_size = crate::metrics::math_size(t, ctx.decl_size);
            let (sup_drop, sub_drop) = c.script_drops(10.0 * t_size);
            (
                base_laid.boxx.height - sup_drop * t_size,
                base_laid.boxx.depth + sub_drop * t_size,
            )
        };
        // The superscript material: an explicit box, or a prime run.
        let sup_box = if primes.is_empty() {
            match sup {
                Some(node) => Some(self.clean_box(node, ctx.map(StyleCtx::sup))?.boxx),
                None => None,
            }
        } else {
            Some(self.prime_run(primes, ctx)?)
        };
        let sub_box = match sub {
            Some(node) => Some(self.clean_box(node, ctx.map(StyleCtx::sub))?.boxx),
            None => None,
        };
        // §756: every script box is widened by \scriptspace.
        let widen = |mut b: MBox| {
            b.width += c.script_space;
            b
        };
        let prepare = |b: MBox| {
            if enclose_ink {
                crate::display::enclose(self, b).map(widen)
            } else {
                Ok(widen(b))
            }
        };
        let (sup_box, sub_box) = (
            sup_box.map(prepare).transpose()?,
            sub_box.map(prepare).transpose()?,
        );
        let base_w = base_laid.boxx.width;
        let mut children = vec![Positioned {
            dx: 0.0,
            dy: 0.0,
            node: MNode::Box(base_laid.boxx),
        }];
        let mut width = base_w;
        let mut height = children[0].node.box_height();
        let mut depth = children[0].node.box_depth();
        match (sup_box, sub_box) {
            (None, None) => {}
            (None, Some(sb)) => {
                // Rule 18b: subscript alone.
                let shift = v
                    .max(c.sub1 * size)
                    .max(sb.height - 0.8 * c.x_height * size);
                width = width.max(base_w + sb.width);
                height = height.max(sb.height - shift);
                depth = depth.max(sb.depth + shift);
                children.push(Positioned {
                    dx: base_w,
                    dy: -shift,
                    node: MNode::Box(sb),
                });
            }
            (Some(sp), None) => {
                // Rule 18c: superscript alone.
                let p = script_p(c, ctx.style) * size;
                let shift = u.max(p).max(sp.depth + 0.25 * c.x_height * size);
                width = width.max(base_w + delta + sp.width);
                height = height.max(sp.height + shift);
                depth = depth.max(sp.depth - shift);
                children.push(Positioned {
                    dx: base_w + delta,
                    dy: shift,
                    node: MNode::Box(sp),
                });
            }
            (Some(sp), Some(sb)) => {
                // Rules 18d–f: both scripts; resolve the clash, then the
                // ⅘ x-height redistribution.
                let p = script_p(c, ctx.style) * size;
                let mut shift_up = u.max(p).max(sp.depth + 0.25 * c.x_height * size);
                let mut shift_down = v.max(c.sub2 * size);
                let theta = c.rule_thickness * size;
                let gap = (shift_up - sp.depth) - (sb.height - shift_down);
                if gap < 4.0 * theta {
                    shift_down += 4.0 * theta - gap;
                    let psi = 0.8 * c.x_height * size - (shift_up - sp.depth);
                    if psi > 0.0 {
                        shift_up += psi;
                        shift_down -= psi;
                    }
                }
                width = width.max(base_w + delta + sp.width).max(base_w + sb.width);
                height = height.max(sp.height + shift_up);
                depth = depth.max(sb.depth + shift_down);
                children.push(Positioned {
                    dx: base_w + delta,
                    dy: shift_up,
                    node: MNode::Box(sp),
                });
                children.push(Positioned {
                    dx: base_w,
                    dy: -shift_down,
                    node: MNode::Box(sb),
                });
            }
        }
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width,
                height,
                depth,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    fn limits_active(&self, base: &Node, ctx: LayCtx) -> bool {
        match &base.kind {
            NodeKind::BigOp {
                limits, integral, ..
            } => match limits {
                Limits::Limits => true,
                Limits::NoLimits => false,
                Limits::Default => ctx.style.style == Style::Display && !integral,
            },
            NodeKind::SideSet { operator, .. } => self.limits_active(operator, ctx),
            NodeKind::OpName { limits, .. } => *limits && ctx.style.style == Style::Display,
            // `\overbrace`/`\underbrace` are `\mathop…\limits` in both plain
            // TeX and amsmath: their scripts center above/below in every
            // style (`\overbrace{x+y}^{n}` puts the n over the brace).
            NodeKind::Accent { accent, .. } => {
                matches!(accent, AccentKind::OverBrace | AccentKind::UnderBrace)
            }
            _ => false,
        }
    }

    /// A run of prime marks as superscript material, each carrying its own
    /// `'` token's span: plain TeX makes `x''` into `x^{\prime\prime}`.
    fn prime_run(&self, primes: &[Span], ctx: LayCtx) -> Result<MBox, MathError> {
        let sup_ctx = ctx.map(StyleCtx::sup);
        let mut children = Vec::new();
        let (mut x, mut height) = (0.0, 0.0_f64);
        for span in primes {
            let prime = self.tex_prime(*span, sup_ctx)?;
            let width = prime.width;
            height = height.max(prime.height);
            children.push(Positioned {
                dx: x,
                dy: 0.0,
                node: MNode::Box(prime),
            });
            x += width;
        }
        Ok(MBox {
            kind: BoxKind::Horizontal,
            width: x,
            height,
            depth: 0.0,
            children,
        })
    }

    /// Plain TeX's `\prime`, cmsy's prime character at the size in force:
    /// its box, and the bundled prime glyph fitted to its ink. The
    /// character is drawn large and sits on the baseline so that, as a
    /// superscript, it reaches down toward the x-height. The bundled glyph
    /// is a small raised tick of a squatter design, so, as accents are, it
    /// is scaled to the character's ink width, centered on its ink and hung
    /// from its ink top (scaled to the ink height it would be twice as
    /// heavy as TeX's stroke).
    fn tex_prime(&self, span: Span, ctx: LayCtx) -> Result<MBox, MathError> {
        let unmapped = MathError::UnmappedChar { ch: '′', span };
        // cmsy's own prime at the style's optical size fits the AFM ink
        // exactly; other faces' primes are fitted to it.
        let Some((face, gid)) = self
            .faces
            .resolve('′', &[FACE_MATH_SYMBOLS, FACE_REGULAR, FACE_SYMBOLS])
            .map(|(face, gid)| {
                self.faces
                    .optical(face, '′', 10.0 * ctx.size())
                    .unwrap_or((face, gid))
            })
        else {
            return Err(unmapped);
        };
        let Some(font) = self.faces.font(face) else {
            return Err(unmapped);
        };
        if self
            .faces
            .tfm_font(face)
            .is_some_and(|tfm| matches!(tfm.name, "cmsy6" | "cmsy8" | "cmsy9"))
        {
            // The added optical cuts have their own authored outline and
            // TFM box. The existing 10/7/5 ink-frame calibration stays fixed.
            return Ok(glyph_box(
                face,
                gid,
                '′',
                span,
                ctx.size(),
                self.char_metrics(face, gid, None),
            ));
        }
        let upm = f64::from(font.units_per_em.max(1));
        let bbox = font.glyph_bbox(gid).unwrap_or([0, 0, 0, 0]);
        let [gl, _, gr, gt] = bbox.map(|v| f64::from(v) / upm);
        let size = ctx.size();
        let symbols = tex_small_font(2, 10.0 * size);
        let metrics = symbols.char(0x30).ok_or(unmapped)?;
        let ink_style = match symbols.name {
            "cmsy5" => Style::ScriptScript,
            "cmsy7" => Style::Script,
            _ => Style::Text,
        };
        let [tl, _, tr, tt] = tex_prime_ink(ink_style);
        let glyph_size = if gr > gl {
            size * (tr - tl) / (gr - gl)
        } else {
            size
        };
        Ok(MBox {
            kind: BoxKind::Horizontal,
            // TFM boxes and the authored ink bounds are distinct: cmsy's
            // prime ink extends above its 0.555557 em TFM height.
            width: metrics.width * size,
            height: metrics.height * size,
            depth: metrics.depth * size,
            children: vec![Positioned {
                dx: (tl + tr) / 2.0 * size - (gl + gr) / 2.0 * glyph_size,
                dy: tt * size - gt * glyph_size,
                node: MNode::Glyph {
                    face,
                    gid,
                    ch: '′',
                    size: glyph_size,
                    span,
                },
            }],
        })
    }

    /// Rules 13/13a: limits above and below a big operator (also the
    /// `\overset` family, which amsmath defines through the same rules).
    fn with_limits(
        &self,
        op: MBox,
        upper: Option<MBox>,
        lower: Option<MBox>,
        ctx: LayCtx,
        delta: f64,
    ) -> MBox {
        let size = ctx.size();
        let c = &self.consts_at(&ctx);
        let width = op
            .width
            .max(upper.as_ref().map_or(0.0, |b| b.width))
            .max(lower.as_ref().map_or(0.0, |b| b.width));
        // TeX reboxes each narrower box to the common width (`rebox`): the
        // new hbox's hpack starts from zero height and depth, so a negative
        // extent (amsmath's `\vbox to-1.4\ex@` over `\dddot`) clamps to 0.
        let extent = |b: &MBox| {
            if b.width < width {
                (b.height.max(0.0), b.depth.max(0.0))
            } else {
                (b.height, b.depth)
            }
        };
        let op_dx = (width - op.width) / 2.0;
        let (op_height, op_depth) = extent(&op);
        let mut height = op_height;
        let mut depth = op_depth;
        let mut children = Vec::new();
        if let Some(up) = upper {
            let (up_height, up_depth) = extent(&up);
            let gap = (c.big_op_spacing1 * size).max(c.big_op_spacing3 * size - up_depth);
            let dy = op_height + gap + up_depth;
            height = dy + up_height + c.big_op_spacing5 * size;
            children.push(Positioned {
                dx: (width - up.width) / 2.0 + delta / 2.0,
                dy,
                node: MNode::Box(up),
            });
        }
        let lower = lower.map(|low| {
            let (low_height, low_depth) = extent(&low);
            let gap = (c.big_op_spacing2 * size).max(c.big_op_spacing4 * size - low_height);
            let dy = -(op_depth + gap + low_height);
            depth = -dy + low_depth + c.big_op_spacing5 * size;
            Positioned {
                dx: (width - low.width) / 2.0 - delta / 2.0,
                dy,
                node: MNode::Box(low),
            }
        });
        // TeX's emission order: upper limit, operator, lower limit.
        children.push(Positioned {
            dx: op_dx,
            dy: 0.0,
            node: MNode::Box(op),
        });
        children.extend(lower);
        MBox {
            kind: BoxKind::Horizontal,
            width,
            height,
            depth,
            children,
        }
    }

    /// Rules 13/13a centered horizontally on `center_x` (the operator midpoint
    /// inside an asymmetric `\sideset` composite) rather than the full box
    /// midpoint, while preserving vertical clearance above and below the whole
    /// composite so limits never collide with side scripts.
    fn with_limits_at_center(
        &self,
        op: MBox,
        center_x: f64,
        upper: Option<MBox>,
        lower: Option<MBox>,
        ctx: LayCtx,
    ) -> MBox {
        let size = ctx.size();
        let c = &self.consts_at(&ctx);
        let up_left = upper.as_ref().map(|b| center_x - b.width / 2.0);
        let low_left = lower.as_ref().map(|b| center_x - b.width / 2.0);
        let min_x = 0.0_f64
            .min(up_left.unwrap_or(0.0))
            .min(low_left.unwrap_or(0.0));
        let max_x = op
            .width
            .max(upper.as_ref().map_or(0.0, |b| center_x + b.width / 2.0))
            .max(lower.as_ref().map_or(0.0, |b| center_x + b.width / 2.0));
        let shift_x = -min_x;
        let width = max_x - min_x;
        let extent = |b: &MBox| {
            if b.width < width {
                (b.height.max(0.0), b.depth.max(0.0))
            } else {
                (b.height, b.depth)
            }
        };
        let (op_height, op_depth) = extent(&op);
        let mut height = op_height;
        let mut depth = op_depth;
        let mut children = Vec::new();
        if let (Some(up), Some(left)) = (upper, up_left) {
            let (up_height, up_depth) = extent(&up);
            let gap = (c.big_op_spacing1 * size).max(c.big_op_spacing3 * size - up_depth);
            let dy = op_height + gap + up_depth;
            height = dy + up_height + c.big_op_spacing5 * size;
            children.push(Positioned {
                dx: left + shift_x,
                dy,
                node: MNode::Box(up),
            });
        }
        let lower = lower.zip(low_left).map(|(low, left)| {
            let (low_height, low_depth) = extent(&low);
            let gap = (c.big_op_spacing2 * size).max(c.big_op_spacing4 * size - low_height);
            let dy = -(op_depth + gap + low_height);
            depth = -dy + low_depth + c.big_op_spacing5 * size;
            Positioned {
                dx: left + shift_x,
                dy,
                node: MNode::Box(low),
            }
        });
        // TeX's emission order: upper limit, operator, lower limit.
        children.push(Positioned {
            dx: shift_x,
            dy: 0.0,
            node: MNode::Box(op),
        });
        children.extend(lower);
        MBox {
            kind: BoxKind::Horizontal,
            width,
            height,
            depth,
            children,
        }
    }

    /// The Tex surface's top level is the body of the Reference's align*:
    /// `\\` rows of `&`-separated cells in r,l pairs, \minalignsep between
    /// pairs, rows opened up by \jot. A row without `&` sits in the
    /// right-aligned first column. Each cell is its own formula, as in
    /// amsmath's template, so a declaration ends with its cell. Unlike the
    /// environment, the box keeps its first row's baseline.
    fn align_star_rows(
        &self,
        items: &[Node],
        ctx: LayCtx,
        span: Span,
        width: f64,
    ) -> Result<MBox, MathError> {
        let cell = |items: &[Node]| {
            let cell_span = match (items.first(), items.last()) {
                (Some(first), Some(last)) => Span {
                    start: first.span.start,
                    end: last.span.end,
                },
                _ => Span {
                    start: span.start,
                    end: span.start,
                },
            };
            Node::new(NodeKind::List(items.to_vec()), cell_span)
        };
        let mut rows: Vec<Vec<Node>> = items
            .split(|n| matches!(n.kind, NodeKind::Linebreak))
            .map(|row| {
                row.split(|n| matches!(n.kind, NodeKind::AlignTab))
                    .map(cell)
                    .collect()
            })
            .collect();
        // A trailing `\\` ends the last row without opening an empty one
        // (\crcr).
        let empty_row = |row: &[Node]| matches!(row, [Node { kind: NodeKind::List(items), .. }] if items.is_empty());
        if rows.len() > 1 && rows.last().is_some_and(|row| empty_row(row)) {
            rows.pop();
        }
        self.grid(
            &rows,
            ctx,
            &Grid {
                align: AlignRule::AlignPairs,
                col_sep: 1.0,
                jot: self.consts.jot,
                first_baseline: true,
                display_width: Some(width),
                ..Grid::centered(1.0)
            },
            span,
        )
    }

    /// Rule 15: generalized fractions (with or without bar, with or
    /// without wrapped delimiters).
    fn fraction(
        &self,
        num: &Node,
        den: &Node,
        spec: FracSpec,
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        let eff = match spec.forced_style {
            // amsmath's style argument is a style primitive, which starts
            // its uncramped variant even in a subscript or radicand.
            Some(forced) => ctx.map(|_| StyleCtx::new(forced)),
            None => ctx,
        };
        // A forced fraction style also selects that style's math fontdimens
        // (including the delimiter target), not the surrounding script cut.
        let c = &self.consts_at(&eff);
        let display = eff.style.style == Style::Display;
        let size = eff.size();
        let mut num_box = self.clean_box(num, eff.map(StyleCtx::num))?.boxx;
        if spec.cfrac.is_some() {
            // amsmath's `\strut` in the numerator: .7 and .3 of the
            // baselineskip at the declared size, a rule of no width (and so
            // no drawn primitive).
            let skip = self.consts.baseline_skip * eff.decl_size;
            num_box.height = num_box.height.max(0.7 * skip);
            num_box.depth = num_box.depth.max(0.3 * skip);
        }
        let den_box = self.clean_box(den, eff.map(StyleCtx::den))?.boxx;
        // `\genfrac`'s explicit thickness is TeX's `\above`: a length, which
        // the math style does not scale.
        let theta = spec.thickness.map_or(c.rule_thickness * size, |length| {
            skip_width(length, eff, self.interword_font(eff))
        });
        let axis = c.axis_height * size;
        // Rule 15b: initial shifts.
        let mut u = if display {
            c.num1
        } else if spec.bar {
            c.num2
        } else {
            c.num3
        } * size;
        let mut v = if display { c.denom1 } else { c.denom2 } * size;
        if spec.bar {
            // Rule 15d: clearances against the bar.
            let phi = if display { 3.0 * theta } else { theta };
            let num_gap = (u - num_box.depth) - (axis + theta / 2.0);
            if num_gap < phi {
                u += phi - num_gap;
            }
            let den_gap = (axis - theta / 2.0) - (den_box.height - v);
            if den_gap < phi {
                v += phi - den_gap;
            }
        } else {
            // Rule 15c: minimum clearance, split evenly.
            let phi = if display { 7.0 * theta } else { 3.0 * theta };
            let gap = (u - num_box.depth) - (den_box.height - v);
            if gap < phi {
                u += (phi - gap) / 2.0;
                v += (phi - gap) / 2.0;
            }
        }
        let inner_width = num_box.width.max(den_box.width);
        // `\cfrac[l]` and `[r]` put `\hfill` (fill glue) beside the
        // numerator, which outranks rebox's `\hss` (fil): flush left or right.
        let num_dx = match spec.cfrac {
            Some(LineAlign::Left) => 0.0,
            Some(LineAlign::Right) => inner_width - num_box.width,
            _ => (inner_width - num_box.width) / 2.0,
        };
        let den_dx = (inner_width - den_box.width) / 2.0;
        let height = u + num_box.height;
        let depth = v + den_box.depth;
        // TeX's emission order: numerator, bar, denominator.
        let mut children = vec![Positioned {
            dx: num_dx,
            dy: u,
            node: MNode::Box(num_box),
        }];
        if spec.bar {
            children.push(Positioned {
                dx: 0.0,
                dy: axis - theta / 2.0,
                node: MNode::Rule {
                    width: inner_width,
                    height: theta,
                    span,
                },
            });
        }
        children.push(Positioned {
            dx: den_dx,
            dy: -v,
            node: MNode::Box(den_box),
        });
        let core = MBox {
            kind: BoxKind::Horizontal,
            width: inner_width,
            height,
            depth,
            children,
        };
        // Rule 15e: wrap in delimiters of the style-fixed size. A fraction
        // without delimiters (\frac, \over) is wrapped in null delimiters,
        // `\nulldelimiterspace` on each side, as TeX's var_delimiter has it.
        let target = if display { c.delim1 } else { c.delim2 } * size;
        let (l, r) = spec
            .delims
            .map_or((None, None), |(l, r)| (Some(l), Some(r)));
        let left =
            self.delimiter_box(&Delim { ch: l, span }, target, eff, DelimSearch::SizeChain)?;
        let right =
            self.delimiter_box(&Delim { ch: r, span }, target, eff, DelimSearch::SizeChain)?;
        let mut parts = vec![left, core, right];
        if spec.cfrac.is_some() {
            // `\kern-\nulldelimiterspace` after the fraction's group.
            parts.push(kern_box(-self.consts.null_delimiter_space));
        }
        Ok(Laid {
            boxx: hcat(parts),
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// Rule 11: radicals, with the plain-TeX degree placement.
    fn radical(
        &self,
        index: Option<&Node>,
        radicand: &Node,
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        let c = &self.consts_at(&ctx);
        let size = ctx.size();
        let x = self.clean_box(radicand, ctx.map(StyleCtx::cramp))?.boxx;
        let theta = c.rule_thickness * size;
        let mut psi = if ctx.style.style == Style::Display {
            theta + 0.25 * c.x_height * size
        } else {
            theta + 0.25 * theta
        };
        let target = x.height + x.depth + psi + theta;
        let sign = self.delimiter_box(
            &Delim {
                ch: Some('√'),
                span,
            },
            target,
            ctx,
            DelimSearch::SizeChain,
        )?;
        // §737: the overbar is as thick as the sign is high (its TFM
        // height), and so is the kern above it: θ at text size, but a script
        // radical whose sign is the text size's surd takes that surd's.
        let bar = self.radical_bar(target, ctx).unwrap_or(theta);
        let sign_total = sign.height + sign.depth;
        let excess = sign_total - bar - (x.height + x.depth + psi);
        if excess > 0.0 {
            psi += excess / 2.0;
        }
        // Vertical frame: radicand baseline at 0; rule sits ψ above the
        // radicand's top; the sign's top aligns with the rule's top. The
        // box's depth is the deeper of the radicand and the sign, as TeX's
        // hpack of the shifted sign and the overbar (§737) has it, and its
        // height includes the overbar's kern of one rule thickness above the
        // rule (§705).
        let rule_y = x.height + psi;
        let sign_dy = rule_y + bar - sign.height;
        let mut pen = 0.0_f64;
        let mut children = Vec::new();
        let mut total_height = rule_y + 2.0 * bar;
        let mut total_depth = x.depth.max(sign.depth - sign_dy);
        // Degree: plain TeX's \r@@t, `\mkern5mu\raise.6\dimen@\copy\rootbox
        // \mkern-10mu\box0` with \dimen@ the radical box's height minus its
        // depth. The degree is its own formula (\setbox\rootbox\hbox{$...$}).
        // A degree narrower than 5mu starts the sign left of the origin, as
        // in TeX.
        if let Some(ix) = index {
            let ix_box = self.formula_box(
                ix,
                LayCtx {
                    style: StyleCtx {
                        style: Style::ScriptScript,
                        cramped: ctx.style.cramped,
                    },
                    ..ctx
                },
            )?;
            let raise = 0.6 * (total_height - total_depth);
            pen += 5.0 / 18.0 * c.quad * size;
            total_height = total_height.max(raise + ix_box.height);
            total_depth = total_depth.max(ix_box.depth - raise);
            let ix_width = ix_box.width;
            children.push(Positioned {
                dx: pen,
                dy: raise,
                node: MNode::Box(ix_box),
            });
            pen += ix_width - 10.0 / 18.0 * c.quad * size;
        }
        let sign_width = sign.width;
        children.push(Positioned {
            dx: pen,
            dy: sign_dy,
            node: MNode::Box(sign),
        });
        pen += sign_width;
        children.push(Positioned {
            dx: pen,
            dy: rule_y,
            node: MNode::Rule {
                width: x.width,
                height: bar,
                span,
            },
        });
        let x_width = x.width;
        children.push(Positioned {
            dx: pen,
            dy: 0.0,
            node: MNode::Box(x),
        });
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width: pen + x_width,
                height: total_height,
                depth: total_depth,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// Rule 12: accents, with the synthesized-skew centering; rules 9/10
    /// for `\overline`/`\underline`.
    fn accent(
        &self,
        kind: AccentKind,
        base: &Node,
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        let c = &self.consts_at(&ctx);
        let size = ctx.size();
        match kind {
            AccentKind::OverLine => {
                let inner = self.clean_box(base, ctx.map(StyleCtx::cramp))?.boxx;
                let theta = c.rule_thickness * size;
                let rule_y = inner.height + 3.0 * theta;
                let width = inner.width;
                Ok(Laid {
                    boxx: MBox {
                        kind: BoxKind::Horizontal,
                        width,
                        height: rule_y + 2.0 * theta,
                        depth: inner.depth,
                        children: vec![
                            Positioned {
                                dx: 0.0,
                                dy: rule_y,
                                node: MNode::Rule {
                                    width,
                                    height: theta,
                                    span,
                                },
                            },
                            Positioned {
                                dx: 0.0,
                                dy: 0.0,
                                node: MNode::Box(inner),
                            },
                        ],
                    },
                    italic: 0.0,
                    char_glyph: None,
                })
            }
            AccentKind::UnderLine => {
                let inner = self.clean_box(base, ctx)?.boxx;
                Ok(Laid {
                    boxx: self.underline_box(inner, ctx, span),
                    italic: 0.0,
                    char_glyph: None,
                })
            }
            AccentKind::OverBrace | AccentKind::UnderBrace => self.brace(kind, base, ctx, span),
            AccentKind::OverRightArrow
            | AccentKind::OverLeftArrow
            | AccentKind::WideHat
            | AccentKind::WideTilde => self.stretchy_accent(kind, base, ctx, span),
            AccentKind::Dddot | AccentKind::Ddddot => {
                // amsmath's `\dddot#1` is `{\mathop{\kern\z@#1}\limits^{\vbox
                // to-1.4\ex@{\kern-\tw@\ex@\hbox{\,\normalfont...}\vss}}}`, with
                // four periods for `\ddddot`. It is no accent: the base is an
                // operator whose upper limit is a row of text periods (rule 13a),
                // so the box is as wide as the row, and the braces make the
                // whole an Ord. The row is amsmath's `\,` (.1667em) and periods
                // of the Reference's T1 text font, ecrm1000, at the declared
                // size; the math style does not scale them.
                const PERIOD_WIDTH: f64 = 0.27771;
                const PERIOD_HEIGHT: f64 = 0.10553;
                const QUAD: f64 = 0.999756;
                let n: u8 = if matches!(kind, AccentKind::Dddot) {
                    3
                } else {
                    4
                };
                let text_size = ctx.decl_size;
                let ex = amsmath_ex(text_size);
                let thin = 0.1667 * QUAD * text_size;
                let advance = PERIOD_WIDTH * text_size;
                let dot = self.text_period(span, ctx)?;
                // The vbox ends in \vss, so its depth is zero, and the row's
                // baseline sits 0.6\ex@ less the row's height above the box's
                // own baseline.
                let row_dy = 0.6 * ex - PERIOD_HEIGHT * text_size;
                let upper = MBox {
                    kind: BoxKind::Horizontal,
                    width: thin + advance * f64::from(n),
                    height: -1.4 * ex,
                    depth: 0.0,
                    children: (0..n)
                        .map(|i| Positioned {
                            dx: thin + advance * f64::from(i),
                            dy: row_dy,
                            node: MNode::Box(dot.clone()),
                        })
                        .collect(),
                };
                // `\kern\z@` makes the nucleus a list, which TeX neither
                // centres on the axis nor shifts the limit by its italic
                // correction.
                let op = self.clean_box(base, ctx)?.boxx;
                Ok(Laid {
                    boxx: self.with_limits(op, Some(upper), None, ctx, 0.0),
                    italic: 0.0,
                    char_glyph: None,
                })
            }
            _ => {
                let base_laid = self.clean_box(base, ctx.map(StyleCtx::cramp))?;
                let combining = accent_char(kind);
                let (math_italic, code, [tl, tb, tr, _]) = tex_accent(kind);
                // The vector is cmmi's own accent character at the style's
                // optical size, TeX's glyph as it is.
                let cmmi = if math_italic {
                    self.faces.tex_glyph(FACE_MATH_ITALIC, code).map(|gid| {
                        self.faces
                            .optical(FACE_MATH_ITALIC, crate::faces::tex_code(code), 10.0 * size)
                            .unwrap_or((FACE_MATH_ITALIC, gid))
                    })
                } else {
                    None
                };
                let (face, gid) = match cmmi {
                    Some(hit) => hit,
                    None => {
                        // The spacing accents of CM come first (cmr10's own
                        // in math mode); a combining mark from another face
                        // only where CM has none.
                        let spacing = accent_spacing_fallback(combining);
                        let resolved = spacing
                            .and_then(|alt| {
                                self.faces
                                    .resolve(alt, &[FACE_REGULAR])
                                    .map(|hit| (alt, hit))
                            })
                            .filter(|&(_, (face, _))| face == FACE_REGULAR)
                            .or_else(|| {
                                self.faces
                                    .resolve(combining, &[FACE_REGULAR, FACE_ITALIC, FACE_SYMBOLS])
                                    .map(|hit| (combining, hit))
                            })
                            .or_else(|| {
                                spacing.and_then(|alt| {
                                    self.faces
                                        .resolve(alt, &[FACE_REGULAR, FACE_SYMBOLS])
                                        .map(|hit| (alt, hit))
                                })
                            });
                        let Some((used, (face, gid))) = resolved else {
                            return Err(MathError::UnmappedChar {
                                ch: combining,
                                span,
                            });
                        };
                        // In math mode the accent is cmr10's own accent
                        // character.
                        self.faces
                            .math_roman(face, used, ctx.text_mode)
                            .unwrap_or((face, gid))
                    }
                };
                let Some(font) = self.faces.font(face) else {
                    return Err(MathError::UnmappedChar {
                        ch: combining,
                        span,
                    });
                };
                let upm = f64::from(font.units_per_em.max(1));
                let bbox = font.glyph_bbox(gid).unwrap_or([0, 0, 0, 0]);
                let [gl, gb, gr, _] = bbox.map(|v| f64::from(v) / upm);
                // Rule 12 with TeX's accent character: its box (the
                // advance) is centered over the base, skewed by the base
                // character's skewchar kern, its baseline at h(x) - min(h(x),
                // x-height). TeX's own character sits at its box; a glyph
                // from another face is scaled to that character's ink width
                // and its ink set where that character's ink sits.
                let (advance, accent_height) = tex_accent_box(math_italic, code, 10.0 * size);
                let scale = if cmmi.is_none() && gr > gl {
                    (tr - tl) / (gr - gl)
                } else {
                    1.0
                };
                let glyph_size = size * scale;
                let h = base_laid.boxx.height;
                let box_dy = h - h.min(c.x_height * size);
                let skew = self.accent_skew(&base_laid, ctx);
                let box_dx = (base_laid.boxx.width - advance * size) / 2.0 + skew;
                let (dx, dy) = if cmmi.is_some() {
                    (box_dx, box_dy)
                } else {
                    (
                        box_dx + tl * size - gl * glyph_size,
                        box_dy + tb * size - gb * glyph_size,
                    )
                };
                let ink_bottom = gb * glyph_size;
                let width = base_laid.boxx.width;
                // The vbox of the accent's box, a kern of -min(h, x-height)
                // and the base: TeX's height, whatever the drawn ink.
                let height = h.max(box_dy + accent_height * size);
                let depth = base_laid.boxx.depth.max(-(dy + ink_bottom));
                let base_box = base_laid.boxx;
                Ok(Laid {
                    boxx: MBox {
                        kind: BoxKind::Horizontal,
                        width,
                        height,
                        depth,
                        children: vec![
                            Positioned {
                                dx,
                                dy,
                                node: MNode::Glyph {
                                    face,
                                    gid,
                                    ch: combining,
                                    size: glyph_size,
                                    span,
                                },
                            },
                            Positioned {
                                dx: 0.0,
                                dy: 0.0,
                                node: MNode::Box(base_box),
                            },
                        ],
                    },
                    italic: 0.0,
                    char_glyph: None,
                })
            }
        }
    }

    /// Environment layout: the matrix family, `cases`, `array` with column
    /// specs, the `align*` class, and `substack` (amsmath's single-column
    /// script-style stack) — column measurement, per-column
    /// alignment, and inter-row spacing per the published rules
    /// (`\arraycolsep`-derived column separation, `\baselineskip` with
    /// `\lineskip` growth between rows, `\jot` opening the `align` rows,
    /// `\vcenter` axis centering), with the matrix family wrapped by the
    /// rule-19 delimiter mechanism.
    fn environment(
        &self,
        name: &str,
        spec: Option<&str>,
        rows: &[Vec<Node>],
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        // The cells recurse through `grid`, so this frame holds only the
        // plan, one grid and one delimiter wrap (see [`Self::lay_node`]).
        let plan = self.environment_plan(name, spec, ctx, span)?;
        let mut boxx = self.grid(rows, plan.cells, &plan.grid, span)?;
        if let Some((left, right)) = plan.delims {
            boxx = self.wrap_delims(boxx, left, right, plan.ctx, span)?;
        }
        Ok(Laid {
            boxx,
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// How an environment lays out: its cells' context, the grid rules, and
    /// the delimiters around the grid.
    fn environment_plan<'a>(
        &self,
        name: &str,
        spec: Option<&str>,
        ctx: LayCtx<'a>,
        span: Span,
    ) -> Result<EnvPlan<'a>, MathError> {
        // These grids are mathematics even when their enclosing document
        // is TexText. A surrounding text face must not leak into cells.
        let ctx = LayCtx {
            text_mode: false,
            alphabet: if ctx.text_mode { None } else { ctx.alphabet },
            ..ctx
        };
        // align*, alignat*, gather* and equation* are displays, so `\everydisplay` sets
        // amsmath's \if@display in their cells, a TexText one's included.
        let ctx = if matches!(name, "align*" | "alignat*" | "gather*" | "equation*") {
            LayCtx {
                in_display: true,
                ..ctx
            }
        } else {
            ctx
        };
        // amsmath sets matrix/cases cells in text style (script styles keep
        // their size); align-class cells are display style.
        let text_cells = ctx.map(|s| StyleCtx {
            style: if s.style == Style::Display {
                Style::Text
            } else {
                s.style
            },
            cramped: s.cramped,
        });
        let plan = |cells, grid, delims| EnvPlan {
            ctx,
            cells,
            grid,
            delims,
        };
        Ok(match name {
            "matrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix" | "Vmatrix" => {
                // amsmath's \env@matrix is an `array` of centered columns
                // (its outer \arraycolsep cancelled).
                let delims = match name {
                    // A bare matrix has no delimiters at all (not even the
                    // null-delimiter kerns a `\left.` would add).
                    "matrix" => None,
                    "pmatrix" => Some((Some('('), Some(')'))),
                    "bmatrix" => Some((Some('['), Some(']'))),
                    "Bmatrix" => Some((Some('{'), Some('}'))),
                    "vmatrix" => Some((Some('|'), Some('|'))),
                    _ => Some((Some('‖'), Some('‖'))),
                };
                plan(
                    text_cells,
                    Grid {
                        array_stretch: Some(1.0),
                        ..Grid::centered(1.0)
                    },
                    delims,
                )
            }
            // The inline matrix: script-size cells, tightened columns
            // and rows (amsmath's 0.7-factor feel).
            "smallmatrix" => plan(
                ctx.map(StyleCtx::sup),
                Grid {
                    col_sep: 0.35,
                    row_factor: 0.7,
                    ..Grid::centered(1.0)
                },
                None,
            ),
            // Text-style cells, left-aligned value and condition
            // columns a quad apart, behind a stretched `{`: amsmath's
            // `array{@{}l@{\quad}l@{}}` with \arraystretch 1.2.
            "cases" => plan(
                text_cells,
                Grid {
                    align: AlignRule::AllLeft,
                    array_stretch: Some(1.2),
                    ..Grid::centered(1.0)
                },
                Some((Some('{'), None)),
            ),
            "array" => {
                let spec_plan = parse_array_spec(spec.unwrap_or(""), span)?;
                plan(
                    text_cells,
                    Grid {
                        align: AlignRule::Columns(spec_plan.aligns),
                        vrules: spec_plan.vrules,
                        outer_pad: 0.5,
                        array_stretch: Some(1.0),
                        ..Grid::centered(1.0)
                    },
                    None,
                )
            }
            // Display-style cells; r,l alternation with the alignment
            // point closed up; \jot opens the rows. `aligned` sets
            // \minalignsep between pairs; `align*`, a display, spreads
            // them across the line.
            "align*" | "aligned" => plan(
                ctx.map(|s| StyleCtx {
                    style: Style::Display,
                    cramped: s.cramped,
                }),
                Grid {
                    align: AlignRule::AlignPairs,
                    col_sep: 1.0,
                    jot: self.consts.jot,
                    display_width: (name == "align*").then_some(LINE_WIDTH),
                    ..Grid::centered(1.0)
                },
                None,
            ),
            // alignat leaves all spacing between pairs to the author. split
            // is the same right/left alignment with exactly one pair.
            "alignedat" | "alignat*" | "split" => plan(
                ctx.map(|s| StyleCtx {
                    style: Style::Display,
                    cramped: s.cramped,
                }),
                Grid {
                    align: AlignRule::AlignPairs,
                    max_columns: crate::commands::alignment_columns(name, spec, span.start)?,
                    jot: self.consts.jot,
                    ..Grid::centered(0.0)
                },
                None,
            ),
            // amsmath's gather: display-style rows, each centred in
            // the widest, opened by \jot; equation* is one such row.
            "gather*" | "gathered" | "equation*" => plan(
                ctx.map(|s| StyleCtx {
                    style: Style::Display,
                    cramped: s.cramped,
                }),
                Grid {
                    jot: self.consts.jot,
                    ..Grid::centered(1.0)
                },
                None,
            ),
            // amsmath's \subarray{c}: every line set in \scriptstyle
            // (forced, whatever the ambient style — that is what makes
            // \substack usable in base position too), centered in one
            // column, \vcenter'd on the axis: the grid engine's
            // single-column case, rows on the shared
            // \baselineskip/\lineskip rule at script size.
            "substack" => plan(
                ctx.map(|_| StyleCtx::new(Style::Script)),
                Grid::centered(1.0),
                None,
            ),
            other => {
                // Parse admits only known environments; a new name landing
                // here is a construct the layout tier does not cover yet.
                return Err(MathError::UnsupportedCommand {
                    name: format!("env:{other}"),
                    span,
                });
            }
        })
    }

    /// Measure and assemble a cell grid: shared column widths, per-row
    /// height/depth, baseline stacking, and `\vcenter` axis centering.
    fn grid(
        &self,
        rows: &[Vec<Node>],
        cell_ctx: LayCtx,
        grid: &Grid,
        span: Span,
    ) -> Result<MBox, MathError> {
        if let Some(limit) = grid.max_columns
            && let Some(cell) = rows.iter().find_map(|row| row.get(limit))
        {
            return Err(MathError::Malformed {
                what: format!("paired alignment permits at most {limit} cells per row"),
                at: cell.span.start,
            });
        }
        let size = cell_ctx.size();
        let c = &self.consts_at(&cell_ctx);
        // 1. Lay every cell.
        let mut cells: Vec<Vec<MBox>> = Vec::new();
        for row in rows {
            let mut out = Vec::new();
            for (j, cell) in row.iter().enumerate() {
                // Each cell is its own formula (`$…$` in the \halign
                // template), so a lone character keeps its rule-17 kern.
                // amsmath sets an align pair's right-hand cell as `{{}##}`:
                // an empty Ord opens it, so a relation or operator there
                // keeps its left-hand space (`a &= b` is `a = b` wide).
                let box_ = if matches!(grid.align, AlignRule::AlignPairs) && j % 2 == 1 {
                    self.formula_box(&opened_by_empty_ord(cell), cell_ctx)?
                } else {
                    self.formula_box(cell, cell_ctx)?
                };
                out.push(box_);
            }
            cells.push(out);
        }
        let ncols = cells.iter().map(Vec::len).max().unwrap_or(0);
        // 2. Column widths and row metrics.
        let mut col_w = vec![0.0_f64; ncols];
        for row in &cells {
            for (j, cell) in row.iter().enumerate() {
                col_w[j] = col_w[j].max(cell.width);
            }
        }
        // An array row is at least as tall and deep as its \@arstrut, which
        // follows the text size in force, not the math style.
        let (strut_h, strut_d) = if grid.text_display {
            let skip = self.baseline_skip_at(&cell_ctx) * cell_ctx.line_stretch;
            (0.7 * skip, 0.3 * skip)
        } else {
            grid.array_stretch.map_or((0.0, 0.0), |stretch| {
                let skip = c.baseline_skip * stretch * cell_ctx.decl_size;
                (0.7 * skip, 0.3 * skip)
            })
        };
        let row_h: Vec<f64> = cells
            .iter()
            .map(|r| r.iter().map(|b| b.height).fold(strut_h, f64::max))
            .collect();
        let row_d: Vec<f64> = cells
            .iter()
            .map(|r| r.iter().map(|b| b.depth).fold(strut_d, f64::max))
            .collect();
        // 3. Column x positions. A display-level align spreads its pairs
        // over the line: every gap, the outer two included, is the line's
        // leftover over (pairs + 1), and at least \minalignsep (amsmath's
        // \align@). The outer gaps carry no ink, so the box keeps only the
        // inner ones.
        #[allow(clippy::cast_precision_loss)]
        let pair_gap = grid
            .display_width
            .filter(|_| matches!(grid.align, AlignRule::AlignPairs))
            .map(|line| {
                let used: f64 = col_w.iter().sum();
                ((line - used) / (ncols.div_ceil(2) as f64 + 1.0)).max(grid.col_sep * size)
            });
        let mut col_x = vec![0.0_f64; ncols];
        let mut x = grid.outer_pad * size;
        for (j, w) in col_w.iter().enumerate() {
            if j > 0 {
                x += match pair_gap {
                    Some(gap) if j % 2 == 0 => gap,
                    _ => grid.sep_before(j) * size,
                };
            }
            col_x[j] = x;
            x += w;
        }
        let total_width = x + grid.outer_pad * size;
        // 4. Row baselines: \baselineskip (+\jot) grown by \lineskip when
        // boxes would touch — the same stacking rule multi-line hlists use.
        // Array rows instead stack depth to height (LaTeX's array sets
        // \baselineskip and \lineskip to zero; the struts space the rows).
        let mut baselines = vec![0.0_f64; cells.len()];
        for i in 1..cells.len() {
            let pitch = if grid.array_stretch.is_some() {
                row_d[i - 1] + row_h[i]
            } else {
                let natural = if grid.text_display {
                    self.baseline_skip_at(&cell_ctx) * cell_ctx.line_stretch + grid.jot * size
                } else {
                    (c.baseline_skip + grid.jot) * grid.row_factor * size
                };
                // \openup\jot raises the \lineskip floor too.
                let min_gap = row_d[i - 1] + row_h[i] + (c.line_skip + grid.jot) * size;
                if grid.text_display {
                    if natural < row_d[i - 1] + row_h[i] {
                        min_gap
                    } else {
                        natural
                    }
                } else {
                    natural.max(min_gap)
                }
            };
            baselines[i] = baselines[i - 1] - pitch;
        }
        // 5. Assemble, then axis-center the whole grid (\vcenter).
        let top = row_h.first().copied().unwrap_or(0.0);
        let bottom =
            baselines.last().copied().unwrap_or(0.0) - row_d.last().copied().unwrap_or(0.0);
        let total = top - bottom;
        let axis = c.axis_height * cell_ctx.size();
        let (height, shift, depth) = if grid.first_baseline {
            (top, 0.0, (-bottom).max(0.0))
        } else {
            let height = total / 2.0 + axis;
            // `shift` is added to every child dy.
            (height, height - top, (total / 2.0 - axis).max(0.0))
        };
        let mut children = Vec::new();
        for (i, row) in cells.into_iter().enumerate() {
            for (j, cell) in row.into_iter().enumerate() {
                let slack = col_w[j] - cell.width;
                let dx = col_x[j] + grid.align.factor(j) * slack;
                children.push(Positioned {
                    dx,
                    dy: baselines[i] + shift,
                    node: MNode::Box(cell),
                });
            }
        }
        // 6. Vertical rules from an `array` spec span the full grid.
        for &before_col in &grid.vrules {
            let theta = c.rule_thickness * size;
            let rule_x = if before_col == 0 {
                (grid.outer_pad * size - theta).max(0.0) / 2.0
            } else if before_col < ncols {
                col_x[before_col] - grid.sep_before(before_col) * size / 2.0 - theta / 2.0
            } else {
                total_width - (grid.outer_pad * size - theta).max(0.0) / 2.0 - theta
            };
            children.push(Positioned {
                dx: rule_x,
                dy: -depth,
                node: MNode::Rule {
                    width: theta,
                    height: height + depth,
                    span,
                },
            });
        }
        Ok(MBox {
            kind: BoxKind::Vertical,
            width: total_width,
            height,
            depth,
            children,
        })
    }

    /// Wrap a box in rule-19-sized delimiters (the matrix family, `cases`).
    fn wrap_delims(
        &self,
        inner: MBox,
        left: Option<char>,
        right: Option<char>,
        ctx: LayCtx,
        span: Span,
    ) -> Result<MBox, MathError> {
        let c = &self.consts_at(&ctx);
        let size = ctx.size();
        let axis = c.axis_height * size;
        let delta = (inner.height - axis).max(inner.depth + axis);
        let target =
            (2.0 * delta * c.delimiter_factor).max(2.0 * delta - c.delimiter_shortfall * size);
        let left_box = self.delimiter_box(
            &Delim { ch: left, span },
            target,
            ctx,
            DelimSearch::SizeChain,
        )?;
        let right_box = self.delimiter_box(
            &Delim { ch: right, span },
            target,
            ctx,
            DelimSearch::SizeChain,
        )?;
        Ok(hcat(vec![left_box, inner, right_box]))
    }

    /// LaTeX's `\overbrace` and `\underbrace` (fontmath.ltx): a `\mathop`
    /// alignment of the base, in display style and centered, and a brace
    /// fill 3 pt from it, with 3 pt more past the fill. The fill is four
    /// cmex pieces, 0.45 em wide and 0.12 em high, joined by rules, so it
    /// is never narrower than 1.8 em ([`Self::cmex_brace_fill`]). Without
    /// cmex10 in the roster a drawn band stands in, centered where the
    /// pieces' ink would be (it curls 0.214 em to either side of their
    /// row). cmex has one size, so neither the fill nor the kerns shrink
    /// in script styles.
    fn brace(
        &self,
        kind: AccentKind,
        base: &Node,
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        let em = ctx.decl_size;
        let under = matches!(kind, AccentKind::UnderBrace);
        let display = LayCtx {
            style: StyleCtx::new(Style::Display),
            ..ctx
        };
        let inner = self.formula_box(base, display)?;
        if let Some(fill) = self.cmex_brace_fill(under, inner.width, em, span) {
            // The fill row's baseline: 3 pt below the base's depth (less
            // the row), or 3 pt above its height; 3 pt more past the row.
            let kern = 0.3 * em;
            let (fill_dy, height, depth) = if under {
                let dy = -(inner.depth + kern + fill.height);
                (dy, inner.height, inner.depth + 2.0 * kern + fill.height)
            } else {
                let dy = inner.height + kern;
                (dy, inner.height + 2.0 * kern + fill.height, inner.depth)
            };
            let width = fill.width;
            let base = Positioned {
                dx: (width - inner.width) / 2.0,
                dy: 0.0,
                node: MNode::Box(inner),
            };
            let fill = Positioned {
                dx: 0.0,
                dy: fill_dy,
                node: MNode::Box(fill),
            };
            // TeX's emission order is top to bottom.
            let children = if under {
                vec![base, fill]
            } else {
                vec![fill, base]
            };
            return Ok(Laid {
                boxx: MBox {
                    kind: BoxKind::Horizontal,
                    width,
                    height,
                    depth,
                    children,
                },
                italic: 0.0,
                char_glyph: None,
            });
        }
        // No cmex10 in the roster: the drawn band, centred where the
        // pieces' ink would be.
        let width = inner.width.max(4.0 * 0.45 * em);
        let stretch_kind = if under {
            crate::drawn::Stretch::UnderBrace
        } else {
            crate::drawn::Stretch::OverBrace
        };
        let band = crate::drawn::stretch(stretch_kind, width, em);
        // The fill's ink center, 3 pt plus half its 0.12 em row from the
        // base; the whole construction adds both kerns and the row.
        let center = 0.3 * em + 0.06 * em;
        let extra = 0.3 * em + 0.12 * em + 0.3 * em;
        let (band_dy, height, depth) = if under {
            let dy = -(inner.depth + center) - band.height / 2.0;
            (dy, inner.height, inner.depth + extra)
        } else {
            let dy = inner.height + center - band.height / 2.0;
            (dy, inner.height + extra, inner.depth)
        };
        let inner_dx = (width - inner.width) / 2.0;
        let band = Positioned {
            dx: 0.0,
            dy: band_dy,
            node: MNode::Path {
                contours: band.contours,
                span,
            },
        };
        let base = Positioned {
            dx: inner_dx,
            dy: 0.0,
            node: MNode::Box(inner),
        };
        // TeX's emission order is top to bottom: the brace over its base,
        // the base over its brace.
        let children = if under {
            vec![base, band]
        } else {
            vec![band, base]
        };
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                width,
                height,
                depth,
                children,
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// LaTeX's `\downbracefill` (under `\underbrace`) or `\upbracefill`
    /// (over `\overbrace`), at least `width` wide: cmex10's four brace
    /// pieces in two pairs, each pair joined by a `\leaders\vrule` as high
    /// as `\braceld` (the fill row), the two rules sharing whatever width
    /// the pieces leave. The order is TeX's `\showbox`:
    /// - `\underbrace`: 0x7C, rule, 0x7B, 0x7A, rule, 0x7D;
    /// - `\overbrace`: 0x7A, rule, 0x7D, 0x7C, rule, 0x7B.
    ///
    /// cmex has one size, so `em` is the declared size. The pieces' ink
    /// curls past the row. `None` when the roster lacks cmex10's pieces.
    fn cmex_brace_fill(&self, under: bool, width: f64, em: f64, span: Span) -> Option<MBox> {
        let codes: [u8; 4] = if under {
            [0x7C, 0x7B, 0x7A, 0x7D]
        } else {
            [0x7A, 0x7D, 0x7C, 0x7B]
        };
        let mut gids = [0_u16; 4];
        for (gid, code) in gids.iter_mut().zip(codes) {
            *gid = self.faces.tex_glyph(FACE_MATH_EXTENSION, code)?;
        }
        let metrics = gids.map(|gid| self.char_metrics(FACE_MATH_EXTENSION, gid, None));
        // \ht of \hbox{$\braceld$}: braceld is 0x7A.
        let braceld = self.faces.tex_glyph(FACE_MATH_EXTENSION, 0x7A)?;
        let row = self.char_metrics(FACE_MATH_EXTENSION, braceld, None).height * em;
        let pieces = metrics.iter().map(|m| m.advance).sum::<f64>() * em;
        let rule = ((width - pieces) / 2.0).max(0.0);
        let ch = if under { '⏟' } else { '⏞' };
        let mut x = 0.0;
        let mut children = Vec::with_capacity(6);
        for (i, (gid, m)) in gids.into_iter().zip(metrics).enumerate() {
            children.push(Positioned {
                dx: x,
                dy: 0.0,
                node: MNode::Glyph {
                    face: FACE_MATH_EXTENSION,
                    gid,
                    ch,
                    size: em,
                    span,
                },
            });
            x += m.advance * em;
            // A fill of no width ships nothing.
            if i % 2 == 0 && rule > 0.0 {
                children.push(Positioned {
                    dx: x,
                    dy: 0.0,
                    node: MNode::Rule {
                        width: rule,
                        height: row,
                        span,
                    },
                });
                x += rule;
            }
        }
        Some(MBox {
            kind: BoxKind::Horizontal,
            width: pieces + 2.0 * rule,
            height: row,
            depth: 0.0,
            children,
        })
    }

    /// The stretchy over-constructions (`\widehat`, `\widetilde`,
    /// `\overrightarrow`, `\overleftarrow`): a drawn band spanning the
    /// base's width. Hats and tildes use accent placement; the amsmath
    /// arrows use a centered alignment with a font-derived minimum width
    /// and arrow-row height. Any width draws — the constructions are total.
    fn stretchy_accent(
        &self,
        kind: AccentKind,
        base: &Node,
        ctx: LayCtx,
        span: Span,
    ) -> Result<Laid, MathError> {
        let size = ctx.size();
        let is_arrow = matches!(kind, AccentKind::OverRightArrow | AccentKind::OverLeftArrow);
        // Primitive accents cramp their base (rule 12); amsmath's
        // overarrow@ alignment starts a fresh $style nucleus$ formula,
        // even inside an already cramped radicand or denominator. As in
        // cancel's fresh formula, an enclosing math alphabet does not leak
        // in; an alphabet explicitly inside the nucleus still applies.
        // Both constructions retain a lone character's italic correction.
        let base_ctx = if is_arrow {
            LayCtx {
                style: StyleCtx::new(ctx.style.style),
                alphabet: None,
                align_rows: false,
                ..ctx
            }
        } else {
            ctx.map(StyleCtx::cramp)
        };
        let inner = self.clean_box(base, base_ctx)?.boxx;
        let stretch_kind = match kind {
            AccentKind::WideHat => crate::drawn::Stretch::Hat,
            AccentKind::WideTilde => crate::drawn::Stretch::Tilde,
            AccentKind::OverRightArrow => crate::drawn::Stretch::RightArrow,
            _ => crate::drawn::Stretch::LeftArrow,
        };
        let arrow_metrics = if is_arrow {
            Some(
                over_arrow_metrics(kind, ctx).ok_or(MathError::UnmappedChar {
                    ch: if kind == AccentKind::OverRightArrow {
                        '→'
                    } else {
                        '←'
                    },
                    span,
                })?,
            )
        } else {
            None
        };
        let width = inner
            .width
            .max(arrow_metrics.map_or(0.25 * size, |(minimum, _)| minimum));
        let band = crate::drawn::stretch(stretch_kind, width, size);
        let height = if let Some((_, row_height)) = arrow_metrics {
            inner.height + row_height
        } else {
            let text_width = self.wide_accent_text_width(base, ctx)?;
            let text_em = self.interword_font(ctx).param(6) * ctx.text_size();
            let (accent_height, x_height) =
                wide_accent_metrics(kind, inner.width, text_width > 2.0 * text_em, ctx).ok_or(
                    MathError::UnmappedChar {
                        ch: if kind == AccentKind::WideHat {
                            '\u{0302}'
                        } else {
                            '\u{0303}'
                        },
                        span,
                    },
                )?;
            inner
                .height
                .max(inner.height + accent_height - inner.height.min(x_height))
        };
        let band_dy = height - band.height;
        let depth = inner.depth;
        let inner_width = inner.width;
        Ok(Laid {
            boxx: MBox {
                kind: BoxKind::Horizontal,
                // Primitive accents have zero advance, even over an empty
                // nucleus; arrows keep their alignment's minimum width.
                width: if !is_arrow {
                    inner_width
                } else {
                    inner_width.max(width)
                },
                height,
                depth,
                children: vec![
                    Positioned {
                        dx: if !is_arrow {
                            (inner_width - width) / 2.0
                        } else {
                            0.0
                        },
                        dy: band_dy,
                        node: MNode::Path {
                            contours: band.contours,
                            span,
                        },
                    },
                    Positioned {
                        dx: if is_arrow {
                            (width - inner_width) / 2.0
                        } else {
                            0.0
                        },
                        dy: 0.0,
                        node: MNode::Box(inner),
                    },
                ],
            },
            italic: 0.0,
            char_glyph: None,
        })
    }

    fn wide_accent_text_width(&self, base: &Node, ctx: LayCtx) -> Result<f64, MathError> {
        let key = WideAccentWidthKey {
            span: base.span,
            alphabet: ctx.alphabet.map(|font| font as u8),
            text_alphabet: ctx.text_alphabet.map(|font| font as u8),
            text_mode: ctx.text_mode,
            text_kerns: ctx.text_kerns,
            decl_size: ctx.decl_size.to_bits(),
            display_glue: ctx.display_glue,
            line_stretch: ctx.line_stretch.to_bits(),
            align_rows: ctx.align_rows,
            in_display: ctx.in_display,
            line_width: ctx.line_width.map(f64::to_bits),
        };
        let cached = ctx
            .wide_accent_widths
            .borrow()
            .get(&key)
            .and_then(|values| values.iter().find(|entry| &entry.node == base))
            .map(|entry| entry.width);
        if let Some(width) = cached {
            return Ok(width);
        }
        // Drop the cache borrow before recursively measuring another accent.
        // amsfonts' mathmeasure starts a fresh text-style formula: an
        // enclosing math alphabet does not leak into it, while an alphabet
        // explicitly inside the nucleus still applies.
        let width = self
            .clean_box(
                base,
                LayCtx {
                    alphabet: None,
                    ..ctx.map(|_| StyleCtx::new(Style::Text))
                },
            )?
            .boxx
            .width;
        ctx.wide_accent_widths
            .borrow_mut()
            .entry(key)
            .or_default()
            .push(WideAccentWidth {
                node: base.clone(),
                width,
            });
        Ok(width)
    }

    fn underline_box(&self, inner: MBox, ctx: LayCtx, span: Span) -> MBox {
        let theta = self.consts_at(&ctx).rule_thickness * ctx.size();
        let rule_y = -(inner.depth + 3.0 * theta) - theta;
        let width = inner.width;
        MBox {
            kind: BoxKind::Horizontal,
            width,
            height: inner.height,
            // TeX's make_under leaves one theta below the rule (tex.web §735).
            depth: -rule_y + theta,
            // TeX's emission order: the base, then the rule under it.
            children: vec![
                Positioned {
                    dx: 0.0,
                    dy: 0.0,
                    node: MNode::Box(inner),
                },
                Positioned {
                    dx: 0.0,
                    dy: rule_y,
                    node: MNode::Rule {
                        width,
                        height: theta,
                        span,
                    },
                },
            ],
        }
    }

    /// Rule 19: `\left…\right`.
    fn left_right(
        &self,
        left: &Delim,
        right: &Delim,
        body: &[Node],
        ctx: LayCtx,
    ) -> Result<Laid, MathError> {
        let c = &self.consts_at(&ctx);
        let size = ctx.size();
        let inner = self.hlist(body, ctx)?;
        let axis = c.axis_height * size;
        let delta = (inner.height - axis).max(inner.depth + axis);
        let target =
            (2.0 * delta * c.delimiter_factor).max(2.0 * delta - c.delimiter_shortfall * size);
        let left_box = self.delimiter_box(left, target, ctx, DelimSearch::SizeChain)?;
        let right_box = self.delimiter_box(right, target, ctx, DelimSearch::SizeChain)?;
        Ok(Laid {
            boxx: hcat(vec![left_box, inner, right_box]),
            italic: 0.0,
            char_glyph: None,
        })
    }

    /// The height of the radical sign TeX's `var_delimiter` sets for
    /// `target` (tex.web §737's `height(y)`): the surd's TFM height in the
    /// font it comes from, or an extensible's top piece's. `None` in a
    /// zero-size style.
    fn radical_bar(&self, target: f64, ctx: LayCtx) -> Option<f64> {
        if ctx.size() <= 0.0 {
            return None;
        }
        let choice = var_delimiter('√', target, ctx.style.style, ctx.decl_size)?;
        let height = match choice.variant {
            DelimVariant::Small { style } => {
                crate::metrics::size_fonts(10.0 * crate::metrics::math_size(style, ctx.decl_size))
                    .0
                    .char(0x70)?
                    .height
            }
            DelimVariant::Cmex => {
                let code = cmex_successor('√', choice.total).unwrap_or(0x76);
                crate::metrics::size_fonts(10.0 * choice.scale)
                    .1
                    .char(code)?
                    .height
            }
        };
        Some(height * choice.scale)
    }

    /// The ADR-0005 delimiter mechanism, complete, at the size TeX's
    /// variant search picks for the target ([`tex_delimiter_total`]):
    /// natural glyph if it covers that size; uniform scaling up to the
    /// `1.25×` ceiling; the
    /// parametric drawn-path construction beyond (the mainline — stroke
    /// weights calibrated against the authored glyphs so the threshold
    /// seam is invisible at a glance, and no requested size can fail).
    /// Axis-centered every way; the null delimiter is a
    /// `nulldelimiterspace` kern. Characters without a drawn construction
    /// keep uniform scaling — nothing regresses past the ceiling.
    fn delimiter_box(
        &self,
        delim: &Delim,
        target_total: f64,
        ctx: LayCtx,
        search: DelimSearch,
    ) -> Result<MBox, MathError> {
        // A null delimiter is `\nulldelimiterspace`, a dimen of 1.2 pt that
        // no style or size scales (tex.web §706).
        let Some(ch) = delim.ch else {
            return Ok(kern_box(self.consts.null_delimiter_space));
        };
        // TeX sets the variant it finds for the target, not the target:
        // every mechanism below draws at that total. The small variant may
        // come from a larger size's font than the style's own.
        let mut small_size = ctx.size();
        let target_total = match search {
            _ if ctx.size() <= 0.0 => target_total,
            DelimSearch::SizeChain => {
                match var_delimiter(ch, target_total, ctx.style.style, ctx.decl_size) {
                    Some(choice) => {
                        let scale = choice.scale;
                        match choice.variant {
                            DelimVariant::Small { .. } => {
                                small_size = scale;
                            }
                            DelimVariant::Cmex => {
                                if let Some(boxx) =
                                    self.cmex_delimiter(ch, choice.total, scale, ctx, delim.span)
                                {
                                    return Ok(boxx);
                                }
                            }
                        }
                        choice.total * scale
                    }
                    None => target_total,
                }
            }
            DelimSearch::Fixed => {
                let total = tex_delimiter_total(ch, target_total / ctx.size());
                if let Some(boxx) = self.cmex_delimiter(ch, total, ctx.size(), ctx, delim.span) {
                    return Ok(boxx);
                }
                total * ctx.size()
            }
        };
        // The small variant is the character's own face, as TeX sets it:
        // cmsy for braces, bars, angles, floors and ceilings, cmmi for the
        // slash, and math family 0 for parentheses and brackets. Family 0 is
        // cmr10 at display and text size, not CM Unicode, whose brackets
        // carry 1.48 times cmr10's ink. Each comes at the style's optical size.
        let Some((face, gid)) = self
            .faces
            .resolve(
                ch,
                &[
                    FACE_MATH_SYMBOLS,
                    FACE_MATH_ITALIC,
                    FACE_REGULAR,
                    FACE_SYMBOLS,
                    FACE_ITALIC,
                ],
            )
            .map(|(face, gid)| {
                self.faces
                    .tex_face(face, ch, 10.0 * small_size, ctx.text_mode)
                    .unwrap_or((face, gid))
            })
        else {
            // No authored glyph at all (e.g. `‖` on a face without it): the
            // drawn construction serves every size, floored at a text-ish
            // height so an empty body still gets a visible delimiter.
            if let Some(d) =
                crate::drawn::delimiter(ch, target_total.max(0.7 * ctx.size()), ctx.size())
            {
                let total = target_total.max(0.7 * ctx.size());
                let axis = self.consts_at(&ctx).axis_height * ctx.size();
                let dy = axis - total / 2.0;
                let (width, dx) = framed(
                    ch,
                    total,
                    ctx.size(),
                    d.width,
                    contour_x_extent(&d.contours),
                );
                return Ok(MBox {
                    kind: BoxKind::Horizontal,
                    width,
                    height: total + dy,
                    depth: (-dy).max(0.0),
                    children: vec![Positioned {
                        dx,
                        dy,
                        node: MNode::Path {
                            contours: d.contours,
                            span: delim.span,
                        },
                    }],
                });
            }
            return Err(MathError::UnmappedChar {
                ch,
                span: delim.span,
            });
        };
        let m = self.char_metrics(face, gid, ctx.text_points());
        let natural_total = (m.height + m.depth) * small_size;
        let scale = if natural_total >= target_total || natural_total <= 0.0 {
            1.0
        } else {
            target_total / natural_total
        };
        if scale > self.consts.delimiter_scale_ceiling
            && let Some(d) = crate::drawn::delimiter(ch, target_total, ctx.size())
        {
            // The drawn mainline: contours span y ∈ [0, target]; center
            // the construction on the axis exactly as a glyph would be.
            let axis = self.consts_at(&ctx).axis_height * ctx.size();
            let dy = axis - target_total / 2.0;
            let (width, dx) = framed(
                ch,
                target_total,
                ctx.size(),
                d.width,
                contour_x_extent(&d.contours),
            );
            return Ok(MBox {
                kind: BoxKind::Horizontal,
                width,
                height: target_total + dy,
                depth: (-dy).max(0.0),
                children: vec![Positioned {
                    dx,
                    dy,
                    node: MNode::Path {
                        contours: d.contours,
                        span: delim.span,
                    },
                }],
            });
        }
        let size = small_size * scale;
        let gh = m.height * size;
        let gd = m.depth * size;
        let axis = self.consts_at(&ctx).axis_height * ctx.size();
        let dy = axis - (gh - gd) / 2.0;
        let ink = self.faces.font(face).and_then(|font| {
            let upm = f64::from(font.units_per_em.max(1));
            font.glyph_bbox(gid).map(|bbox| {
                (
                    f64::from(bbox[0]) / upm * size,
                    f64::from(bbox[2]) / upm * size,
                )
            })
        });
        let (width, dx) = framed(ch, target_total, small_size, m.advance * size, ink);
        Ok(MBox {
            kind: BoxKind::Horizontal,
            width,
            height: gh + dy,
            depth: (gd - dy).max(0.0),
            children: vec![Positioned {
                dx,
                dy,
                node: MNode::Glyph {
                    face,
                    gid,
                    ch,
                    size,
                    span: delim.span,
                },
            }],
        })
    }
}

impl Engine {
    /// cmex's own delimiter at a total TeX's `var_delimiter` lands on
    /// (`total` ems of the cmex font at `size`): a 1.2, 1.8, 2.4 or 3.0 em
    /// successor glyph, or past those the extensible recipe built from
    /// cmex's pieces as tex.web §713 stacks them — top, repeaters, middle,
    /// repeaters, bottom, each piece's char box filling its slot. Centred on
    /// the style's axis; the box width is the glyph's TFM width. Below text
    /// size the font is the actual cmex7/8/9 optical cut, with its own
    /// TFM box and outline. `None` at the small
    /// variant, when the roster lacks cmex10, or when `ch` has no cmex form
    /// at `total` (characters TeX does not chain), which leaves the drawn
    /// construction to serve.
    fn cmex_delimiter(
        &self,
        ch: char,
        total: f64,
        size: f64,
        ctx: LayCtx,
        span: Span,
    ) -> Option<MBox> {
        if total <= 1.0 + 1e-9 {
            return None;
        }
        let top = self.consts_at(&ctx).axis_height * ctx.size() + total * size / 2.0;
        let face = FaceSet::extension_face(10.0 * size);
        let piece = |code: u8| self.faces.tex_glyph(face, code);
        let glyph = |gid: u16, dy: f64| Positioned {
            dx: 0.0,
            dy,
            node: MNode::Glyph {
                face,
                gid,
                ch,
                size,
                span,
            },
        };
        let mut children = Vec::new();
        let width_gid;
        if let Some(code) = cmex_successor(ch, total) {
            let gid = piece(code)?;
            // The successor's TFM height is its ink top (0.04 em); its box,
            // height plus depth `total`, centers on the axis.
            let m = self.char_metrics(face, gid, None);
            children.push(glyph(gid, top - m.height * size));
            width_gid = gid;
        } else {
            let recipe = cmex_recipe(ch)?;
            let fixed = recipe.top.map_or(0.0, |(_, h)| h)
                + recipe.mid.map_or(0.0, |(_, h)| h)
                + recipe.bot.map_or(0.0, |(_, h)| h);
            let (rep, rep_size) = recipe.rep;
            let sides = if recipe.mid.is_some() { 2.0 } else { 1.0 };
            let per_side = ((total - fixed) / (rep_size * sides)).round().max(0.0);
            // A recipe of at most 3.6 em of fixed pieces plus whole
            // repeaters: the count is small and exact.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let per_side = per_side as usize;
            let rep_gid = piece(rep)?;
            let mut slots: Vec<(u16, f64)> = Vec::new();
            if let Some((code, h)) = recipe.top {
                slots.push((piece(code)?, h));
            }
            slots.extend(std::iter::repeat_n((rep_gid, rep_size), per_side));
            if let Some((code, h)) = recipe.mid {
                slots.push((piece(code)?, h));
                slots.extend(std::iter::repeat_n((rep_gid, rep_size), per_side));
            }
            if let Some((code, h)) = recipe.bot {
                slots.push((piece(code)?, h));
            }
            // tex.web §713 stacks the pieces' char boxes in a vlist, so each
            // baseline sits its TFM height below the top of its slot (0.04 em
            // for the round and square tops and bottoms and the radical's
            // top); the designed overlaps then join every piece.
            let mut y = top;
            for (gid, h) in slots {
                let height = self.char_metrics(face, gid, None).height;
                children.push(glyph(gid, y - height * size));
                y -= h * size;
            }
            width_gid = rep_gid;
        }
        // TeX's box is the TFM width; the Type 1 advance is that width
        // rounded to 1/1000 em, which would drift every delimited array.
        let advance = self.char_metrics(face, width_gid, None).advance;
        let width = if face == FACE_MATH_EXTENSION {
            // Keep the established text-cut rounding (and its bit-locked
            // layouts); the optical cuts use their own exact TFM width.
            tex_delimiter_frame(ch, total).map_or(advance, |(width, _, _)| width)
        } else {
            advance
        } * size;
        Some(MBox {
            kind: BoxKind::Horizontal,
            width,
            height: top,
            depth: (total * size - top).max(0.0),
            children,
        })
    }
}

/// cmex10's successor of `ch` at a `\big`-family total: its code at 1.2,
/// 1.8, 2.4 or 3.0 em (tex.web's `charlist` from the small variant).
fn cmex_successor(ch: char, total: f64) -> Option<u8> {
    let codes: [u8; 4] = match ch {
        '(' => [0x00, 0x10, 0x12, 0x20],
        ')' => [0x01, 0x11, 0x13, 0x21],
        '[' => [0x02, 0x68, 0x14, 0x22],
        ']' => [0x03, 0x69, 0x15, 0x23],
        '⌊' => [0x04, 0x6A, 0x16, 0x24],
        '⌋' => [0x05, 0x6B, 0x17, 0x25],
        '⌈' => [0x06, 0x6C, 0x18, 0x26],
        '⌉' => [0x07, 0x6D, 0x19, 0x27],
        '{' => [0x08, 0x6E, 0x1A, 0x28],
        '}' => [0x09, 0x6F, 0x1B, 0x29],
        '⟨' | '〈' => [0x0A, 0x44, 0x1C, 0x2A],
        '⟩' | '〉' => [0x0B, 0x45, 0x1D, 0x2B],
        '/' => [0x0E, 0x2E, 0x1E, 0x2C],
        '\\' => [0x0F, 0x2F, 0x1F, 0x2D],
        '√' => [0x70, 0x71, 0x72, 0x73],
        _ => return None,
    };
    [1.2, 1.8, 2.4, 3.0]
        .iter()
        .position(|size| (total - size).abs() < 1e-9)
        .map(|i| codes[i])
}

/// A cmex10 extensible recipe: optional top, middle and bottom pieces and
/// the repeater, each as (code, nominal total in ems).
struct CmexRecipe {
    top: Option<(u8, f64)>,
    mid: Option<(u8, f64)>,
    bot: Option<(u8, f64)>,
    rep: (u8, f64),
}

/// cmex10's extensible recipes (cmex10.tfm's `exten` table).
fn cmex_recipe(ch: char) -> Option<CmexRecipe> {
    let r =
        |top: Option<u8>, mid: Option<u8>, bot: Option<u8>, rep: u8, sizes: [f64; 4]| CmexRecipe {
            top: top.map(|c| (c, sizes[0])),
            mid: mid.map(|c| (c, sizes[1])),
            bot: bot.map(|c| (c, sizes[2])),
            rep: (rep, sizes[3]),
        };
    const ROUND: [f64; 4] = [1.8, 0.0, 1.8, 0.6];
    const BRACE: [f64; 4] = [0.9, 1.8, 0.9, 0.3];
    const RADICAL: [f64; 4] = [0.6, 0.0, 1.8, 0.6];
    Some(match ch {
        '√' => r(Some(0x76), None, Some(0x74), 0x75, RADICAL),
        '(' => r(Some(0x30), None, Some(0x40), 0x42, ROUND),
        ')' => r(Some(0x31), None, Some(0x41), 0x43, ROUND),
        '[' => r(Some(0x32), None, Some(0x34), 0x36, ROUND),
        ']' => r(Some(0x33), None, Some(0x35), 0x37, ROUND),
        '⌈' => r(Some(0x32), None, None, 0x36, ROUND),
        '⌉' => r(Some(0x33), None, None, 0x37, ROUND),
        '⌊' => r(None, None, Some(0x34), 0x36, ROUND),
        '⌋' => r(None, None, Some(0x35), 0x37, ROUND),
        '{' => r(Some(0x38), Some(0x3C), Some(0x3A), 0x3E, BRACE),
        '}' => r(Some(0x39), Some(0x3D), Some(0x3B), 0x3E, BRACE),
        '|' => r(None, None, None, 0x0C, ROUND),
        '‖' => r(None, None, None, 0x0D, ROUND),
        _ => return None,
    })
}

/// σ13/σ14/σ15 selection for rule 18.
fn script_p(c: &MathConstants, style: StyleCtx) -> f64 {
    if style.cramped {
        c.sup3
    } else if style.style == Style::Display {
        c.sup1
    } else {
        c.sup2
    }
}

/// The `\big` family's total sizes in ems: the cmex variants TeX lands on,
/// 1.2, 1.8, 2.4 and 3.0 em, axis-centered. Their heights are the plain-TeX
/// struts (8.5, 11.5, 14.5 and 17.5 pt at 10 pt), which are not the totals.
fn fixed_delim_target(size: DelimSize) -> f64 {
    match size {
        DelimSize::Big => 1.2,
        DelimSize::BBig => 1.8,
        DelimSize::Bigg => 2.4,
        DelimSize::BBigg => 3.0,
    }
}

/// TeX's `var_delimiter` (tex.web §706–§713) over cmex10: the total height
/// plus depth, in ems, of the variant TeX sets for delimiter `ch` when it
/// must cover `target` ems. A target within the small variant (cmr10's and
/// cmsy10's delimiters are all 1.0 em) is the face's own glyph and comes
/// back unchanged. Past it TeX takes the first of cmex10's successors, 1.2,
/// 1.8, 2.4 and 3.0 em, that covers the target. Past those it builds the
/// extensible recipe: its fixed pieces plus as many repeaters as cover the
/// target. A brace repeats on both sides of its middle piece, 2 × 0.3 em
/// per step. Angles and slashes have no recipe, so TeX stops at their
/// largest variant even when it falls short. Bars have no successors, only
/// the repeater. Characters TeX does not chain keep the exact target.
fn tex_delimiter_total(ch: char, target: f64) -> f64 {
    // (successors, extensible recipe as (fixed pieces, step)), ems.
    const SUCCESSORS: &[f64] = &[1.2, 1.8, 2.4, 3.0];
    let (successors, recipe): (&[f64], Option<(f64, f64)>) = match ch {
        '(' | ')' | '[' | ']' | '{' | '}' => (SUCCESSORS, Some((3.6, 0.6))),
        '⌈' | '⌉' | '⌊' | '⌋' => (SUCCESSORS, Some((1.8, 0.6))),
        '√' => (SUCCESSORS, Some((2.4, 0.6))),
        '⟨' | '⟩' | '〈' | '〉' | '/' | '\\' => (SUCCESSORS, None),
        '|' | '‖' => (&[], Some((0.0, 0.6))),
        _ => return target,
    };
    if !target.is_finite() || target <= 1.0 {
        return target;
    }
    // TeX compares scaled points exactly. In decimal ems an exact hit such
    // as `\Big|`'s 1.8 em is 3 × 0.6 only up to rounding, so the
    // comparisons forgive 1e-9 em.
    let need = target - 1e-9;
    if let Some(&size) = successors.iter().find(|&&size| size >= need) {
        return size;
    }
    match recipe {
        Some((fixed, step)) => fixed + ((need - fixed) / step).ceil().max(0.0) * step,
        None => successors.last().copied().unwrap_or(target),
    }
}

/// How a delimiter's size is found. `\left`, `\right`, radicals and
/// fraction delimiters walk TeX's size chain ([`var_delimiter`]); the
/// `\big` family keeps cmex10 at the style's size.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DelimSearch {
    SizeChain,
    Fixed,
}

/// The font a delimiter variant comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DelimVariant {
    /// The small variant (cmr, cmmi or cmsy), from the font of a style's
    /// size.
    Small { style: Style },
    /// cmex: a successor or an extensible, from cmex7 below text size, as
    /// amsfonts declares the OMX family, or cmex10.
    Cmex,
}

/// The variant TeX's `var_delimiter` sets.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DelimChoice {
    variant: DelimVariant,
    /// The font's size, ems of the 10 pt em (1.0, 0.7 or 0.5).
    scale: f64,
    /// The variant's height plus depth, ems of its font; an extensible's is
    /// the height TeX builds it to.
    total: f64,
}

/// TeX's `var_delimiter` (tex.web §707) for `ch` covering `target` ems (of
/// the 10 pt em) in `style`. The small variant is tried in the style's font
/// and then in each larger size's up to text size; then the large variant's
/// charlist, in cmex7 below text size and cmex10 at it. Each candidate
/// counts only if larger than the largest so far, the first to cover the
/// target wins, and an extensible ends the search at once. So in a script
/// `\left(` that needs more than cmr7's paren takes cmr10's, and past that
/// skips cmex7's 1.2 em paren (smaller than cmr10's) for its 1.8 em one.
/// `None` for a character TeX does not chain.
fn var_delimiter(ch: char, target: f64, style: Style, declared: f64) -> Option<DelimChoice> {
    // The small variant: plain TeX's \delcode and \delimiter family and
    // code (0 cmr, 1 cmmi, 2 cmsy).
    let small: Option<(u8, u8)> = match ch {
        '(' => Some((0, 0x28)),
        ')' => Some((0, 0x29)),
        '[' => Some((0, 0x5B)),
        ']' => Some((0, 0x5D)),
        '/' => Some((1, 0x3D)),
        '⌊' => Some((2, 0x62)),
        '⌋' => Some((2, 0x63)),
        '⌈' => Some((2, 0x64)),
        '⌉' => Some((2, 0x65)),
        '{' => Some((2, 0x66)),
        '}' => Some((2, 0x67)),
        '⟨' | '〈' => Some((2, 0x68)),
        '⟩' | '〉' => Some((2, 0x69)),
        '|' => Some((2, 0x6A)),
        '‖' => Some((2, 0x6B)),
        '\\' => Some((2, 0x6E)),
        '√' => Some((2, 0x70)),
        _ => None,
    };
    let (family, code) = small?;
    let sizes: &[Style] = match style {
        Style::Display | Style::Text => &[Style::Text],
        Style::Script => &[Style::Script, Style::Text],
        Style::ScriptScript => &[Style::ScriptScript, Style::Script, Style::Text],
    };
    let mut best: Option<DelimChoice> = None;
    let mut largest = 0.0_f64;
    // A candidate counts only when larger than the largest so far; it wins
    // when it covers the target (`u >= v`, compared in scaled points by TeX,
    // so 1e-9 em forgives decimal rounding).
    let mut try_variant = |choice: DelimChoice| -> bool {
        let u = choice.total * choice.scale;
        if u > largest + 1e-9 {
            largest = u;
            best = Some(choice);
            return u >= target - 1e-9;
        }
        false
    };
    for &size in sizes {
        let scale = crate::metrics::math_size(size, declared);
        let points = 10.0 * scale;
        let font = tex_small_font(family, points);
        if let Some(c) = font.char(code)
            && try_variant(DelimChoice {
                variant: DelimVariant::Small { style: size },
                scale,
                total: c.height + c.depth,
            })
        {
            return best;
        }
    }
    // The large variant's charlist: cmex's successors, then its extensible.
    // Each successor at its nominal total, which its TFM height plus depth
    // matches to 2e-6 em (cmex10's 2.4 em paren is 2.4000015).
    let successors: Vec<(f64, u8)> = [1.2, 1.8, 2.4, 3.0]
        .iter()
        .filter_map(|&total| cmex_successor(ch, total).map(|code| (total, code)))
        .collect();
    for &size in sizes {
        let scale = crate::metrics::math_size(size, declared);
        let font = crate::metrics::size_fonts(10.0 * scale).1;
        for &(total, code) in &successors {
            if font.char(code).is_some()
                && try_variant(DelimChoice {
                    variant: DelimVariant::Cmex,
                    scale,
                    total,
                })
            {
                return best;
            }
        }
        if cmex_recipe(ch).is_some() {
            // §713 builds the extensible to the target from the pieces, the
            // same heights in cmex7 and cmex10. A bar has no successors, so
            // its extensible covers modest targets too.
            return Some(DelimChoice {
                variant: DelimVariant::Cmex,
                scale,
                total: tex_delimiter_total(ch, target / scale),
            });
        }
    }
    best
}

/// The cmex10 frame of the variant TeX sets for `ch` at `total` ems: its box
/// width (the TFM width; for an extensible, its repeater's, as tex.web §713
/// builds it) and the left and right edges of its ink (cmex10.afm, the union
/// of an extensible's pieces), in ems. `None` for the small variant, which
/// is the face's own glyph, and for characters TeX does not chain. Rows run
/// 1.2, 1.8, 2.4 and 3.0 em, then the extensible.
fn tex_delimiter_frame(ch: char, total: f64) -> Option<(f64, f64, f64)> {
    type Frame = (f64, f64, f64);
    let frames: &[Frame] = match ch {
        '(' => &[
            (0.458336, 0.152, 0.413),
            (0.597224, 0.180, 0.560),
            (0.736115, 0.208, 0.700),
            (0.791670, 0.236, 0.757),
            (0.875003, 0.291, 0.842),
        ],
        ')' => &[
            (0.458336, 0.044, 0.305),
            (0.597224, 0.036, 0.416),
            (0.736115, 0.035, 0.527),
            (0.791670, 0.034, 0.555),
            (0.875003, 0.032, 0.583),
        ],
        '[' => &[
            (0.416669, 0.202, 0.394),
            (0.472224, 0.226, 0.453),
            (0.527781, 0.250, 0.513),
            (0.583336, 0.275, 0.571),
            (0.666669, 0.326, 0.659),
        ],
        ']' => &[
            (0.416669, 0.022, 0.214),
            (0.472224, 0.018, 0.245),
            (0.527781, 0.014, 0.277),
            (0.583336, 0.011, 0.307),
            (0.666669, 0.007, 0.340),
        ],
        '⌊' | '⌈' => &[
            (0.472224, 0.202, 0.449),
            (0.527781, 0.226, 0.509),
            (0.583336, 0.250, 0.568),
            (0.638891, 0.275, 0.627),
            (0.666669, 0.326, 0.659),
        ],
        '⌋' | '⌉' => &[
            (0.472224, 0.022, 0.269),
            (0.527781, 0.018, 0.301),
            (0.583336, 0.014, 0.332),
            (0.638891, 0.011, 0.363),
            (0.666669, 0.007, 0.340),
        ],
        '{' | '}' => &[
            (0.583336, 0.113, 0.469),
            (0.666669, 0.119, 0.547),
            (0.750002, 0.131, 0.618),
            (0.805560, 0.144, 0.661),
            (0.888891, 0.170, 0.718),
        ],
        '⟨' | '〈' => &[
            (0.472224, 0.098, 0.393),
            (0.611113, 0.112, 0.522),
            (0.750002, 0.125, 0.652),
            (0.805560, 0.139, 0.697),
        ],
        '⟩' | '〉' => &[
            (0.472224, 0.078, 0.373),
            (0.611113, 0.088, 0.498),
            (0.750002, 0.097, 0.624),
            (0.805560, 0.108, 0.666),
        ],
        '/' | '\\' => &[
            (0.577779, 0.056, 0.521),
            (0.811114, 0.056, 0.754),
            (1.044447, 0.056, 0.987),
            (1.277781, 0.056, 1.221),
        ],
        // Bars have no successors: past the small variant they are built.
        '|' => return (total > 1.0 + 1e-9).then_some((0.333334, 0.145, 0.188)),
        '‖' => return (total > 1.0 + 1e-9).then_some((0.555557, 0.145, 0.410)),
        _ => return None,
    };
    if let Some(i) = [1.2, 1.8, 2.4, 3.0]
        .iter()
        .position(|size| (total - size).abs() < 1e-9)
    {
        return frames.get(i).copied();
    }
    // Past 3.0 em only an extensible recipe (a fifth row) reaches.
    if total > 3.0 {
        frames.get(4).copied()
    } else {
        None
    }
}

/// How many `\intop`s amsmath's `\MultiIntegral` sets for a multiple
/// integral: `\iint` 2, `\iiint` 3, `\iiiint` 4. `None` for every other
/// operator, `\oiint` included (amsmath has none).
const fn multi_integral_count(ch: char) -> Option<u8> {
    match ch {
        '∬' => Some(2),
        '∭' => Some(3),
        '⨌' => Some(4),
        _ => None,
    }
}

/// The space amsmath's `\ints@b` opens a limits-carrying multiple integral's
/// `\mathop` with, in mu: `\mkern7mu\mathchoice{\mkern2mu}{}{}{}`.
const fn multi_integral_lead(display: bool) -> f64 {
    if display { 9.0 } else { 7.0 }
}

/// cmex10's text and display code positions of a big operator.
const fn big_op_codes(ch: char) -> Option<(u8, u8)> {
    Some(match ch {
        '∑' => (0x50, 0x58),
        '∏' => (0x51, 0x59),
        '∫' => (0x52, 0x5A),
        '∮' => (0x48, 0x49),
        '⋃' => (0x53, 0x5B),
        '⋂' => (0x54, 0x5C),
        '⨄' => (0x55, 0x5D),
        '⋀' => (0x56, 0x5E),
        '⋁' => (0x57, 0x5F),
        '∐' => (0x60, 0x61),
        '⨀' => (0x4A, 0x4B),
        '⨁' => (0x4C, 0x4D),
        '⨂' => (0x4E, 0x4F),
        '⨆' => (0x46, 0x47),
        _ => return None,
    })
}

/// cmex10's frame for big operator `ch` in its text or display variant: the
/// TFM width and italic correction, and the left and right edges of its ink
/// (cmex10.afm), in ems. `None` where cmex10 has no single character
/// (amsmath builds `\iint` and its kin from `\int`).
fn tex_op_frame(ch: char, display: bool) -> Option<(f64, f64, f64, f64)> {
    type Frame = (f64, f64, f64, f64);
    let [text, shown]: [Frame; 2] = match ch {
        '∑' => [(1.055559, 0.0, 0.056, 0.999), (1.444448, 0.0, 0.056, 1.387)],
        '∏' | '∐' => [(0.944447, 0.0, 0.056, 0.887), (1.277781, 0.0, 0.056, 1.221)],
        '∫' | '∮' => [
            (0.472223, 0.194446, 0.056, 0.609),
            (0.555557, 0.444446, 0.056, 0.943),
        ],
        '⋃' | '⋂' | '⨄' | '⋀' | '⋁' | '⨆' => {
            [(0.833336, 0.0, 0.056, 0.776), (1.111115, 0.0, 0.056, 1.054)]
        }
        '⨀' | '⨁' | '⨂' => [(1.111115, 0.0, 0.056, 1.054), (1.511116, 0.0, 0.056, 1.454)],
        _ => return None,
    };
    Some(if display { shown } else { text })
}

/// A big operator set without scripts keeps its italic correction in its
/// box, as TeX's clean_box of the operator character does (tex.web §749):
/// a lone display `\int` is cmex's 0.5556 em width plus its 0.4444 em
/// correction. A scripted operator reaches the line as a script box, which
/// places δ itself (the superscript sits δ further right than the
/// subscript).
fn lone_op_box(node: &Node, mut laid: Laid) -> Laid {
    if matches!(node.kind, NodeKind::BigOp { .. }) {
        laid.boxx.width += laid.italic;
        laid.italic = 0.0;
    }
    laid
}

/// The box width and ink offset for a delimiter construction of box width
/// `width` and ink `[x0, x1]` (absolute units), when TeX's variant at
/// `total` has a cmex10 frame: the box takes TeX's width, and the ink edge
/// that faces the content lands where cmex's does (the right edge of an
/// opening delimiter, the left of a closing one, the centre of a bar or
/// slash), so the gap to the content is TeX's whatever the drawn ink's
/// weight. Without a frame the construction keeps its own box.
fn framed(ch: char, total: f64, em: f64, width: f64, ink: Option<(f64, f64)>) -> (f64, f64) {
    let (Some((advance, cx0, cx1)), Some((x0, x1))) = (tex_delimiter_frame(ch, total / em), ink)
    else {
        return (width, 0.0);
    };
    let dx = match ch {
        '(' | '[' | '{' | '⌈' | '⌊' | '⟨' | '〈' => cx1 * em - x1,
        ')' | ']' | '}' | '⌉' | '⌋' | '⟩' | '〉' => cx0 * em - x0,
        _ => (cx0 + cx1) / 2.0 * em - (x0 + x1) / 2.0,
    };
    (advance * em, dx)
}

/// The horizontal ink extent of quadratic contours: line ends, and each
/// quad's true extremum where it bulges past its ends (a control point
/// alone would overstate a curve's reach).
fn contour_x_extent(contours: &[crate::mbox::PathContour]) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut take = |x: f64| {
        lo = lo.min(x);
        hi = hi.max(x);
    };
    for contour in contours {
        let mut at = contour.start.0;
        take(at);
        for seg in &contour.segments {
            match seg {
                crate::mbox::PathSeg::Line { to } => at = to.0,
                crate::mbox::PathSeg::Quad { ctrl, to } => {
                    let denom = at - 2.0 * ctrl.0 + to.0;
                    if denom != 0.0 {
                        let t = (at - ctrl.0) / denom;
                        if t > 0.0 && t < 1.0 {
                            let u = 1.0 - t;
                            take(u * u * at + 2.0 * t * u * ctrl.0 + t * t * to.0);
                        }
                    }
                    at = to.0;
                }
            }
            take(at);
        }
    }
    (lo <= hi).then_some((lo, hi))
}

fn text_face(ctx: LayCtx) -> FaceId {
    match ctx.alphabet {
        Some(MathFont::Bold) => FACE_BOLD,
        Some(MathFont::Italic) => FACE_ITALIC,
        Some(MathFont::Typewriter) => FACE_TYPEWRITER,
        Some(MathFont::SansSerif) => FACE_SANS,
        _ => FACE_REGULAR,
    }
}

/// A primitive accent survives singleton groups (tex.web §1186), and
/// rule 12 transfers its scripts only when its nucleus is a character.
/// Constructed over/under accents and compound nuclei keep rule 18.
fn character_accent_nucleus(mut node: &Node) -> Option<&Node> {
    while let NodeKind::List(items) = &node.kind {
        let [only] = items.as_slice() else {
            return None;
        };
        node = only;
    }
    match &node.kind {
        NodeKind::Accent {
            accent:
                AccentKind::Hat
                | AccentKind::Check
                | AccentKind::Tilde
                | AccentKind::Acute
                | AccentKind::Grave
                | AccentKind::Dot
                | AccentKind::Ddot
                | AccentKind::Breve
                | AccentKind::Bar
                | AccentKind::Vec
                | AccentKind::Ring
                | AccentKind::WideHat
                | AccentKind::WideTilde,
            base,
        } => Some(base),
        _ => None,
    }
}

/// The accent character plain TeX's `\mathaccent` sets for `kind`: its
/// code in cmr (or cmmi, for the vector), and its ink's left, bottom, right
/// and top in ems from cmr10's (cmmi10's) AFM metrics.
const fn tex_accent(kind: AccentKind) -> (bool, u8, [f64; 4]) {
    match kind {
        AccentKind::Hat => (false, 0x5E, [0.116, 0.540, 0.383, 0.694]),
        AccentKind::Check => (false, 0x14, [0.118, 0.516, 0.381, 0.638]),
        AccentKind::Tilde => (false, 0x7E, [0.083, 0.575, 0.416, 0.668]),
        AccentKind::Acute => (false, 0x13, [0.206, 0.510, 0.392, 0.698]),
        AccentKind::Grave => (false, 0x12, [0.107, 0.510, 0.293, 0.698]),
        AccentKind::Dot => (false, 0x5F, [0.085, 0.563, 0.192, 0.669]),
        AccentKind::Ddot => (false, 0x7F, [0.103, 0.569, 0.396, 0.669]),
        AccentKind::Breve => (false, 0x15, [0.100, 0.522, 0.399, 0.694]),
        AccentKind::Bar => (false, 0x16, [0.069, 0.559, 0.430, 0.590]),
        AccentKind::Vec => (true, 0x7E, [0.182, 0.516, 0.625, 0.714]),
        AccentKind::Ring => (false, 0x17, [0.279, 0.541, 0.470, 0.716]),
        _ => (false, 0x5E, [0.116, 0.540, 0.383, 0.694]),
    }
}

/// The small math-family fonts at the actual point size: 0 roman,
/// 1 math italic, 2 symbols, as in TeX's delimiter codes.
fn tex_small_font(family: u8, points: f64) -> &'static crate::tfm::TfmFont {
    use crate::tfm::{
        CMMI5, CMMI6, CMMI7, CMMI8, CMMI9, CMMI10, CMMI12, CMR5, CMR6, CMR7, CMR8, CMR9, CMR10,
        CMR12, CMR17,
    };
    match family {
        0 => match points {
            p if p < 5.5 => &CMR5,
            p if p < 6.5 => &CMR6,
            p if p < 7.5 => &CMR7,
            p if p < 8.5 => &CMR8,
            p if p < 9.5 => &CMR9,
            p if p >= 16.0 => &CMR17,
            p if p >= 11.5 => &CMR12,
            _ => &CMR10,
        },
        1 => match points {
            p if p < 5.5 => &CMMI5,
            p if p < 6.5 => &CMMI6,
            p if p < 7.5 => &CMMI7,
            p if p < 8.5 => &CMMI8,
            p if p < 9.5 => &CMMI9,
            p if p >= 11.5 => &CMMI12,
            _ => &CMMI10,
        },
        _ => crate::metrics::size_fonts(points).0,
    }
}

/// amsmath's arrowfill@ has one smashed relbar and one arrow, with two
/// -7mu kerns and a zero-natural-width leader between them. The arrow
/// supplies the row's height/depth; no interline glue separates that row
/// from the nucleus. Use the actual optical symbol font for both mu and
/// character metrics, including script and declared font sizes.
fn over_arrow_metrics(kind: AccentKind, ctx: LayCtx) -> Option<(f64, f64)> {
    let size = ctx.size();
    let font = tex_small_font(2, 10.0 * size);
    let arrow = font.char(match kind {
        AccentKind::OverRightArrow => 0x21,
        AccentKind::OverLeftArrow => 0x20,
        _ => return None,
    })?;
    let bar = font.char(0x00)?;
    Some((
        (bar.width + arrow.width - 14.0 * font.param(6) / 18.0) * size,
        (arrow.height.max(0.0) + arrow.depth.max(0.0)) * size,
    ))
}

/// TeX's wide-hat/tilde successor chains, including amsfonts' branch to MSBM
/// above two text-style ems. Drawing remains ADR-0005's calibrated band;
/// its top follows make_math_accent's height and x-height overlap.
fn wide_accent_metrics(
    kind: AccentKind,
    width: f64,
    use_ams: bool,
    ctx: LayCtx,
) -> Option<(f64, f64)> {
    let (cmex_start, ams_start) = match kind {
        AccentKind::WideHat => (0x62, 0x5B),
        AccentKind::WideTilde => (0x65, 0x5D),
        _ => return None,
    };
    let size = ctx.size();
    let points = 10.0 * size;
    let (font, accent) = if use_ams {
        let font = match points {
            p if p < 6.0 => &crate::tfm::MSBM5,
            p if p < 8.0 => &crate::tfm::MSBM7,
            _ => &crate::tfm::MSBM10,
        };
        let mut accent = font.char(ams_start)?;
        let larger = font.char(ams_start + 1)?;
        if larger.width * size <= width {
            accent = larger;
        }
        (font, accent)
    } else {
        let font = crate::metrics::size_fonts(points).1;
        let mut accent = font.char(cmex_start)?;
        for code in [cmex_start + 1, cmex_start + 2] {
            let larger = font.char(code)?;
            if larger.width * size > width {
                break;
            }
            accent = larger;
        }
        (font, accent)
    };
    Some((accent.height * size, font.param(5) * size))
}

/// The accent's TFM box at the actual point size: TeX's char_box,
/// whose width is the character's width plus
/// its italic correction (tex.web §709, 0.5 + 0.1538 em for cmmi10's
/// vector), and the character's height.
fn tex_accent_box(math_italic: bool, code: u8, points: f64) -> (f64, f64) {
    let font = tex_small_font(u8::from(math_italic), points);
    font.char(code)
        .map_or((0.5, 0.694_445), |c| (c.width + c.italic, c.height))
}

/// Authored prime ink calibration, separate from its exact TFM box.
/// The caller selects the optical cut actually used, including declared
/// sizes that differ from the nominal math style.
const fn tex_prime_ink(style: Style) -> [f64; 4] {
    match style {
        Style::Display | Style::Text => [0.029, 0.045, 0.262, 0.559],
        Style::Script => [0.048, 0.041, 0.299, 0.559],
        Style::ScriptScript => [0.093, 0.038, 0.370, 0.559],
    }
}

const fn accent_char(kind: AccentKind) -> char {
    match kind {
        AccentKind::Hat => '\u{0302}',
        AccentKind::Check => '\u{030C}',
        AccentKind::Tilde => '\u{0303}',
        AccentKind::Acute => '\u{0301}',
        AccentKind::Grave => '\u{0300}',
        AccentKind::Dot => '\u{0307}',
        AccentKind::Ddot => '\u{0308}',
        AccentKind::Breve => '\u{0306}',
        AccentKind::Bar => '\u{0304}',
        AccentKind::Vec => '\u{20D7}',
        AccentKind::Ring => '\u{030A}',
        _ => '\u{0302}',
    }
}

/// Grid parameters for one environment family (ems, of the cell size).
struct Grid {
    /// Per-column horizontal alignment.
    align: AlignRule,
    /// A declared pair count, or split's single pair. Other grids are unchanged.
    max_columns: Option<usize>,
    /// Space between adjacent columns (`2\arraycolsep`-derived; the
    /// `align` rule reads it as the between-pairs `\minalignsep`).
    col_sep: f64,
    /// Padding at the grid's outer edges (`array`'s `\arraycolsep`).
    outer_pad: f64,
    /// Extra opening of the natural row skip (`align`'s `\jot`).
    jot: f64,
    /// Multiplier on the natural row skip (`smallmatrix` tightening).
    row_factor: f64,
    /// Vertical rules before these column indices (an `array` spec's `|`;
    /// `ncols` means after the last column).
    vrules: Vec<usize>,
    /// Keep the first row's baseline (the Tex surface's align* rows)
    /// instead of `\vcenter`ing the grid on the axis.
    first_baseline: bool,
    /// A paragraph-level amsmath display uses text struts and the
    /// declared size's baseline skip, rather than an inline vcenter.
    text_display: bool,
    /// LaTeX's `array` rows: every row carries `\@arstrut` (height
    /// 0.7\baselineskip, depth 0.3\baselineskip, both times this
    /// `\arraystretch`), and rows stack depth to height with no
    /// interline glue. `None` for the baselineskip-stacked grids.
    array_stretch: Option<f64>,
    /// A display-level `align`'s line width (ems): its column pairs spread
    /// across the line. `None` keeps `col_sep` between pairs (`aligned`).
    display_width: Option<f64>,
}

/// An environment's layout plan ([`Engine::environment`]).
struct EnvPlan<'a> {
    /// The environment's own context (a display sets amsmath's
    /// `\if@display`); its delimiters are sized in it.
    ctx: LayCtx<'a>,
    /// The cells' context.
    cells: LayCtx<'a>,
    /// The grid rules.
    grid: Grid,
    /// The delimiters around the grid, if any (`None` inside is TeX's
    /// null delimiter).
    delims: Option<(Option<char>, Option<char>)>,
}

/// The Reference page's `\linewidth`, 345 pt (the standalone class's
/// article geometry), in ems: the width display environments span.
const LINE_WIDTH: f64 = 34.5;

impl Grid {
    /// All-centered columns with the given separation — the matrix baseline.
    fn centered(col_sep: f64) -> Self {
        Self {
            first_baseline: false,
            text_display: false,
            array_stretch: None,
            display_width: None,
            align: AlignRule::AllCenter,
            max_columns: None,
            col_sep,
            outer_pad: 0.0,
            jot: 0.0,
            row_factor: 1.0,
            vrules: Vec::new(),
        }
    }

    /// The separation inserted before column `j` (j ≥ 1). The `align` rule
    /// closes up the r,l pair around its alignment point and separates
    /// *pairs* by `col_sep`.
    fn sep_before(&self, j: usize) -> f64 {
        if matches!(self.align, AlignRule::AlignPairs) && j % 2 == 1 {
            0.0
        } else {
            self.col_sep
        }
    }
}

/// How a grid aligns cells within their columns.
enum AlignRule {
    /// Every column centered (the matrix family).
    AllCenter,
    /// Every column left (`cases`).
    AllLeft,
    /// Per-column from an `array` spec; columns past the spec center.
    Columns(Vec<CellAlign>),
    /// `align`-class r,l alternation.
    AlignPairs,
}

impl AlignRule {
    /// The slack fraction placed left of a cell in column `j`.
    fn factor(&self, j: usize) -> f64 {
        match self {
            Self::AllCenter => 0.5,
            Self::AllLeft => 0.0,
            Self::Columns(cols) => match cols.get(j) {
                Some(CellAlign::Left) => 0.0,
                Some(CellAlign::Right) => 1.0,
                Some(CellAlign::Center) | None => 0.5,
            },
            Self::AlignPairs => {
                if j.is_multiple_of(2) {
                    1.0 // the left column of a pair sets right, toward the point
                } else {
                    0.0 // the right column sets left, away from it
                }
            }
        }
    }
}

/// One `array` column's alignment.
enum CellAlign {
    /// `l`.
    Left,
    /// `c`.
    Center,
    /// `r`.
    Right,
}

/// A parsed `array` column spec: alignments plus vertical-rule positions.
struct ArrayPlan {
    aligns: Vec<CellAlign>,
    vrules: Vec<usize>,
}

/// Parse an `array` column spec. The tier-1 surface covers `l`, `c`, `r`,
/// and `|`; anything else is a precise refusal naming the character.
fn parse_array_spec(spec: &str, span: Span) -> Result<ArrayPlan, MathError> {
    let mut aligns = Vec::new();
    let mut vrules = Vec::new();
    for ch in spec.chars() {
        match ch {
            'l' => aligns.push(CellAlign::Left),
            'c' => aligns.push(CellAlign::Center),
            'r' => aligns.push(CellAlign::Right),
            '|' => vrules.push(aligns.len()),
            c if c.is_whitespace() => {}
            other => {
                return Err(MathError::Malformed {
                    what: format!(
                        "unsupported array column-spec character {other:?} \
                         (the tier-1 surface covers l, c, r, |)"
                    ),
                    at: span.start,
                });
            }
        }
    }
    Ok(ArrayPlan { aligns, vrules })
}

/// `{}` followed by `cell`'s items: amsmath's `{{}##}` right-hand align
/// cell. The empty group is an Ord atom with no ink.
fn opened_by_empty_ord(cell: &Node) -> Node {
    let start = Span {
        start: cell.span.start,
        end: cell.span.start,
    };
    let mut items = vec![Node::new(NodeKind::List(Vec::new()), start)];
    match &cell.kind {
        NodeKind::List(body) => items.extend(body.iter().cloned()),
        _ => items.push(cell.clone()),
    }
    Node::new(NodeKind::List(items), cell.span)
}

/// A zero-height horizontal kern box.
fn kern_box(width: f64) -> MBox {
    MBox {
        kind: BoxKind::Horizontal,
        width,
        height: 0.0,
        depth: 0.0,
        children: Vec::new(),
    }
}

/// Concatenate boxes horizontally on a shared baseline.
fn hcat(boxes: Vec<MBox>) -> MBox {
    let mut x = 0.0_f64;
    let mut height = 0.0_f64;
    let mut depth = 0.0_f64;
    let mut children = Vec::new();
    for b in boxes {
        height = height.max(b.height);
        depth = depth.max(b.depth);
        let w = b.width;
        children.push(Positioned {
            dx: x,
            dy: 0.0,
            node: MNode::Box(b),
        });
        x += w;
    }
    MBox {
        kind: BoxKind::Horizontal,
        width: x,
        height,
        depth,
        children,
    }
}

/// `boxx` laid under a `\color` declaration: the same dimensions, its
/// primitives coloured unless a nested declaration already coloured them.
fn colored_box(color: Color, boxx: MBox) -> MBox {
    MBox {
        kind: boxx.kind,
        width: boxx.width,
        height: boxx.height,
        depth: boxx.depth,
        children: vec![Positioned {
            dx: 0.0,
            dy: 0.0,
            node: MNode::Colored(color, boxx),
        }],
    }
}

impl MNode {
    fn box_height(&self) -> f64 {
        match self {
            Self::Box(b) | Self::Colored(_, b) => b.height,
            _ => 0.0,
        }
    }
    fn box_depth(&self) -> f64 {
        match self {
            Self::Box(b) | Self::Colored(_, b) => b.depth,
            _ => 0.0,
        }
    }
}

/// LaTeX's `\sfcode`s under `\nonfrenchspacing` (read from TeX under the
/// Reference's template): sentence-ending punctuation 3000, `:` 2000, `;`
/// 1500, `,` 1250, capital letters 999, and the closing marks `)`, `'` and
/// `]` 0, which leave the factor as it was. The curly quotes stand for the
/// `'` and `` ` `` they are made of.
fn sfcode(ch: char) -> u16 {
    match ch {
        '.' | '?' | '!' => 3000,
        ':' => 2000,
        ';' => 1500,
        ',' => 1250,
        'A'..='Z' => 999,
        ')' | '\'' | ']' | '\u{2019}' | '\u{201D}' => 0,
        _ => 1000,
    }
}

/// The space factor after a character (tex.web §1034): a code of 0 keeps
/// it; a code above 1000 right after a capital (factor 999) gives 1000, so
/// `U.S. Army` keeps ordinary spaces.
fn space_factor_after(factor: u16, ch: char) -> u16 {
    match sfcode(ch) {
        0 => factor,
        code if code <= 1000 || factor >= 1000 => code,
        _ => 1000,
    }
}

/// The space factor after a list's material. Text characters set it,
/// including inside a font switch (`\emph{end.}`); declarations, spaces and
/// ties leave it; anything else (math, a box) makes it 1000.
fn space_factor_through(nodes: &[Node], factor: u16) -> u16 {
    nodes.iter().fold(factor, |factor, node| match &node.kind {
        NodeKind::TextEllipsis => (0..3).fold(factor, |f, _| space_factor_after(f, '.')),
        NodeKind::TextRun { text, .. } => text
            .chars()
            .filter(|ch| *ch != ' ')
            .fold(factor, space_factor_after),
        NodeKind::TextStyled { body, .. } | NodeKind::List(body) => {
            space_factor_through(body, factor)
        }
        NodeKind::StyleChange(_)
        | NodeKind::SizeChange(_)
        | NodeKind::ColorChange(_)
        | NodeKind::AlignChange(_)
        | NodeKind::LineSpacing(_)
        | NodeKind::Space(_)
        | NodeKind::Skip(_)
        | NodeKind::DisplayKern { .. }
        | NodeKind::Tie
        | NodeKind::Fragment(_) => factor,
        _ => 1000,
    })
}

/// The group-scoped text face, shared by inline and paragraph layout.
fn text_style_ctx(style: TextStyle, ctx: LayCtx<'_>) -> LayCtx<'_> {
    let alphabet = Some(match style {
        // Underlining decorates the current text without selecting a font.
        // Keep both contexts: nested math islands can use a different
        // alphabet from the surrounding text.
        TextStyle::Underline => {
            return LayCtx {
                text_mode: true,
                ..ctx
            };
        }
        TextStyle::Bold => MathFont::Bold,
        TextStyle::Emph | TextStyle::Italic => MathFont::Italic,
        TextStyle::Roman => MathFont::Roman,
        TextStyle::Typewriter => MathFont::Typewriter,
        TextStyle::SansSerif => MathFont::SansSerif,
    });
    LayCtx {
        text_mode: true,
        alphabet,
        text_alphabet: alphabet,
        ..ctx
    }
}

/// A laid paragraph line, broken when a [`Paragraph`] is given and the
/// line is wider than it; each resulting line keeps `ctx`, the context its
/// material ended in.
fn paragraph_lines<'a>(
    line: MBox,
    ctx: LayCtx<'a>,
    paragraph: Option<Paragraph>,
    out: &mut Vec<(MBox, LayCtx<'a>)>,
) {
    match paragraph {
        Some(paragraph) if line.width > paragraph.width => {
            out.extend(
                break_paragraph(line, paragraph)
                    .into_iter()
                    .map(|part| (part, ctx)),
            );
        }
        _ => out.push((line, ctx)),
    }
}

/// Break one laid line into the lines TeX's line breaker chooses
/// ([`crate::linebreak`]) at its breakable glue, each glue being a legal
/// break when a box precedes it. A break drops the glue after it; a line
/// wider than the paragraph shrinks its glue, as far as the glue allows.
/// Lines are never stretched: the ragged alignments put their slack in
/// `\leftskip` and `\rightskip`.
fn break_paragraph(line: MBox, paragraph: Paragraph) -> Vec<MBox> {
    use crate::linebreak::{Breakpoint, Params, Totals, break_lines, sp};
    let children = &line.children;
    let count = children.len();
    let glue = |k: usize| match &children[k].node {
        MNode::Glue(spec) => Some(*spec),
        _ => None,
    };
    // Each child's left edge (a glue child is placed at its right edge),
    // and the running stretch and shrink before it.
    let start: Vec<f64> = children
        .iter()
        .map(|child| match &child.node {
            MNode::Glue(spec) => child.dx - spec.natural,
            _ => child.dx,
        })
        .collect();
    let mut running = Vec::with_capacity(count + 1);
    let (mut stretch, mut shrink) = (0, 0);
    for k in 0..count {
        running.push((stretch, shrink));
        if let Some(spec) = glue(k) {
            stretch += sp(spec.stretch);
            shrink += sp(spec.shrink);
        }
    }
    running.push((stretch, shrink));
    let totals = |k: usize, x: f64| Totals {
        width: sp(x),
        stretch: running[k].0,
        shrink: running[k].1,
    };
    let Some(last) = (0..count).rev().find(|&k| glue(k).is_none()) else {
        return vec![line];
    };
    // The paragraph's end drops its last glue (\par's \unskip).
    let end_x = if last + 1 < count {
        start[last + 1]
    } else {
        line.width
    };
    let mut points = Vec::new();
    let mut spans = Vec::new();
    for k in 1..count {
        let Some(spec) = glue(k) else { continue };
        if !spec.breakable || glue(k - 1).is_some() {
            continue;
        }
        let Some(next) = (k + 1..count).find(|&m| glue(m).is_none()) else {
            continue;
        };
        points.push(Breakpoint {
            before: totals(k, start[k]),
            after: totals(next, start[next]),
            penalty: 0,
            flagged: false,
        });
        spans.push((k, next));
    }
    let params = Params::tex_text(paragraph.width, paragraph.align == LineAlign::Center);
    let chosen = break_lines(&points, totals(last + 1, end_x), &params);
    if chosen.is_empty() {
        return vec![line];
    }
    let mut lines = Vec::with_capacity(chosen.len() + 1);
    let mut first = 0;
    for index in chosen {
        let (glue_at, next) = spans[index];
        lines.push(set_line(
            &children[first..glue_at],
            start[first],
            start[glue_at],
            paragraph.width,
        ));
        first = next;
    }
    lines.push(set_line(
        &children[first..=last],
        start[first],
        end_x,
        paragraph.width,
    ));
    lines
}

/// One broken line from `left` to `right` of the original line: its
/// children moved to the line's own origin, its glue shrunk when it is
/// wider than `width` (TeX's glue set, §664: by the ratio that fits, at
/// most the whole shrink).
fn set_line(children: &[Positioned<MNode>], left: f64, right: f64, width: f64) -> MBox {
    let natural = right - left;
    let shrink: f64 = children
        .iter()
        .map(|child| match &child.node {
            MNode::Glue(spec) => spec.shrink,
            _ => 0.0,
        })
        .sum();
    let ratio = if natural > width && shrink > 0.0 {
        ((natural - width) / shrink).min(1.0)
    } else {
        0.0
    };
    let mut shift = left;
    let mut height = 0.0_f64;
    let mut depth = 0.0_f64;
    let moved = children
        .iter()
        .map(|child| {
            if let MNode::Glue(spec) = &child.node {
                shift += ratio * spec.shrink;
            }
            if let MNode::Box(inner) | MNode::Colored(_, inner) = &child.node {
                height = height.max(inner.height + child.dy);
                depth = depth.max(inner.depth - child.dy);
            }
            Positioned {
                dx: child.dx - shift,
                dy: child.dy,
                node: child.node.clone(),
            }
        })
        .collect();
    MBox {
        kind: BoxKind::Horizontal,
        width: natural - ratio * shrink,
        height,
        depth,
        children: moved,
    }
}

/// A single positioned glyph box.
/// LaTeX's `\check@icr`: `\textit` and `\emph`, in a slanted font, end with
/// their last character's italic correction (`\/`), cmti10's. Running text
/// that goes on with a period or comma (`\nocorrlist`) drops it. In
/// mathematics the correction sits inside the text box, so a math `.` after
/// it does not. A body that ends in a space, or in a character cmti10's OT1
/// table does not share with ASCII, takes none.
fn slanted_text_correction(node: &Node, next: Option<&Node>, ctx: LayCtx) -> Option<f64> {
    let NodeKind::TextStyled {
        style: TextStyle::Italic | TextStyle::Emph,
        body,
    } = &node.kind
    else {
        return None;
    };
    let nocorr = |node: &Node| matches!(&node.kind, NodeKind::TextRun { text, .. } if text.starts_with(['.', ',']));
    if next.is_some_and(nocorr) {
        return None;
    }
    let last = last_text_char(body)?;
    if !last.is_ascii_alphanumeric() {
        return None;
    }
    let italic = crate::tfm::CMTI10.char(u8::try_from(last).ok()?)?.italic;
    (italic > 0.0).then(|| italic * ctx.size())
}

/// The last character a text body sets, if the body ends in one.
fn last_text_char(nodes: &[Node]) -> Option<char> {
    match &nodes.last()?.kind {
        NodeKind::TextRun { text, .. } => text.chars().last(),
        NodeKind::Symbol { ch, .. } => Some(*ch),
        NodeKind::List(items)
        | NodeKind::Text { body: items }
        | NodeKind::TextStyled { body: items, .. } => last_text_char(items),
        _ => None,
    }
}

/// The run and rise (ems) of the picture `\line` cancel.sty's `\@can@slash`
/// draws over a body `width` wide and `total` tall, in TeX's scaled-point
/// arithmetic. The line font's slopes are few, so the body's proportions
/// pick one. A wide body gets a shallow slope over its width plus 2 pt. A
/// tall body gets a steep slope over its total height plus 2 pt, with the
/// run a fraction of that height. The floors are 2 pt (width), 6 pt
/// (height) and 8 pt (the measured side). LaTeX's `\@sline` then lays
/// line-font characters end to end and moves the last back to end at the
/// run. It raises that one by whole thousandths of a character's height,
/// so the rise is the tiling's, a little short of the slope's. One case
/// departs from TeX: a run shorter than one character draws nothing in
/// LaTeX (it warns). Here it keeps its slope's rise.
fn cancel_line(width: f64, total: f64) -> (f64, f64) {
    const PT: i64 = 65_536;
    const SP_PER_EM: f64 = 655_360.0;
    #[allow(clippy::cast_possible_truncation)]
    let sp = |em: f64| (em * SP_PER_EM).round() as i64;
    // `\ifcase` on the truncated ratio: 0, 1, 2, 3, or 4 and beyond.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let case = |ratio: i64| ratio.clamp(0, 4) as usize;
    let w = sp(width).max(2 * PT);
    let t = sp(total).max(6 * PT);
    let ((x, y), run) = if t < w {
        let w = w.max(8 * PT);
        let i = case(t * 5 / w);
        ([(6, 1), (4, 1), (2, 1), (4, 3), (1, 1)][i], w + 2 * PT)
    } else {
        let t = t.max(8 * PT) + 2 * PT;
        let i = case(w * 5 / t);
        // `\dimen@ .16\totalheight`: TeX reads the factor in 2^-16 units.
        let factor = [10_486, 16_384, 32_768, 49_152, 65_536][i];
        (
            [(1, 6), (1, 4), (1, 2), (3, 4), (1, 1)][i],
            t * factor / 65_536,
        )
    };
    // line10's characters: the long side 10 pt, the short side its slope's
    // share of that, as the TFM rounds it.
    let long = 10 * PT;
    let short = |a: i64, b: i64| (long * a + b / 2) / b;
    let (cw, ch) = if x >= y {
        (long, short(y, x))
    } else {
        (short(x, y), long)
    };
    let whole = (run - 1) / cw;
    let rise = if run < cw {
        run * y / x
    } else {
        ch * whole + ch * ((run - cw * whole) * 1000 / cw) / 1000
    };
    #[allow(clippy::cast_precision_loss)]
    let em = |sp: i64| sp as f64 / SP_PER_EM;
    (em(run), em(rise))
}

/// `\hspace`'s glue in layout units (ems of the 10 pt design size). A fixed
/// length stays fixed under size declarations and math styles, as in TeX.
/// Ems and exes are the text font's, cmr10's quad and x-height at the
/// declared size, the font `\hspace` reads in math mode too.
/// amsgen's `\ex@` at a declared size factor (`\compute@ex@`), in ems of the
/// 10 pt design size: 1 pt at 10 pt; each half point of size away from 10 pt
/// moves it by a factor 0.97 towards 0 pt (smaller) or 2 pt (larger); 1.5 pt
/// above 20 pt.
fn amsmath_ex(decl_size: f64) -> f64 {
    let points = 10.0 * decl_size;
    if points > 20.0 {
        return 0.15;
    }
    // amsgen's own loop: one factor of 0.97 per half point away from 10 pt,
    // less its 1000 sp fudge. Repeated multiplication, not `powf`, keeps the
    // certified path off platform libm (ADR-0010).
    let mut remaining = (2.0 * (10.0 - points)).abs() - 1000.0 / 65536.0;
    let mut fuzz = 1.0_f64;
    while remaining > 0.0 {
        fuzz *= 0.97;
        remaining -= 1.0;
    }
    let delta = 1.0 - fuzz;
    0.1 * if points < 10.0 {
        1.0 - delta
    } else {
        1.0 + delta
    }
}

fn skip_width(length: Length, ctx: LayCtx, font: &crate::tfm::TfmFont) -> f64 {
    /// A point is a tenth of the 10 pt design size's em.
    const POINT: f64 = 0.1;
    #[allow(clippy::cast_precision_loss)]
    let value = length.sp as f64 / 65536.0;
    match length.unit {
        LengthUnit::Fixed => value * POINT,
        LengthUnit::Em => value * font.param(6) * ctx.text_size(),
        LengthUnit::Ex => value * font.param(5) * ctx.text_size(),
    }
}

fn glyph_box(face: FaceId, gid: u16, ch: char, span: Span, size: f64, m: GlyphMetrics) -> MBox {
    MBox {
        kind: BoxKind::Horizontal,
        width: m.advance * size,
        height: m.height * size,
        depth: m.depth * size,
        children: vec![Positioned {
            dx: 0.0,
            dy: 0.0,
            node: MNode::Glyph {
                face,
                gid,
                ch,
                size,
                span,
            },
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::amsmath_ex;

    /// TeX's `\the\ex@` after math at each LaTeX size (article, amsmath):
    /// 1.0, 0.94089, 0.88527, 1.11473, 1.23982 and 1.5 pt at 10, 9, 8, 12,
    /// 14.4 and 20.74 pt. TeX rounds each `0.97` step to whole sp, so the
    /// float loop lands within a few sp.
    #[test]
    fn ex_follows_amsgen_at_each_size() {
        for (decl_size, tex_pt) in [
            (1.0, 1.0),
            (0.9, 0.94089),
            (0.8, 0.88527),
            (1.2, 1.11473),
            (1.44, 1.23982),
            (2.074, 1.5),
        ] {
            let ex_pt = amsmath_ex(decl_size) * 10.0;
            assert!(
                (ex_pt - tex_pt).abs() < 1e-4,
                "at {decl_size}: {ex_pt} pt against TeX's {tex_pt} pt"
            );
        }
    }
}
