//! Node-tree → MathML Core serializer.
//!
//! Deterministic: attribute order is fixed per element, every element has an
//! explicit close tag (no self-closing form), and text/attr values are XML
//! escaped. The walk never panics; a hostile or fragment tree still yields a
//! well-formed fragment.

use crate::atom::AtomClass;
use crate::node::{
    AccentKind, CancelKind, Delim, FracSpec, FragmentKind, Length, LengthUnit, Limits, LineAlign,
    LogoKind, MathFont, Node, NodeKind, PhantomKind, SpaceKind, Span, StackKind, TextStyle,
};
use crate::style::Style;

const MATHML_NS: &str = "http://www.w3.org/1998/Math/MathML";

/// Capacity-hint multiplier: MathML output bytes per TeX source byte.
/// Measured over the repo math fixtures plus the round-2 pass-20 math-heavy
/// corpus (120 distinct (tex, display) shapes, 6,046 occurrence-weighted
/// renders): ratio min 4.74, distinct p50 8.88, occurrence-weighted median
/// 7.94; together with the floor below, 8x covers every measured shape —
/// see tests/artifacts/perf/round2-reserve-r1-mathml-presize/ratio-measurement.txt.
const MATHML_BYTES_PER_TEX_BYTE: usize = 8;

/// Capacity-hint floor covering the fixed `<math …>` wrapper: the largest
/// output for a one-byte TeX source is 83 B (`+`), so 160 B doubles that
/// margin and absorbs every measured short formula on its own.
const MATHML_CAPACITY_FLOOR: usize = 160;

/// Serialize `node` as a complete `<math>…</math>` fragment.
///
/// `display = true` sets `display="block"` (TeX display / `$$`); `false` sets
/// `display="inline"` (`$…$`).
#[must_use]
pub fn to_mathml(node: &Node, display: bool) -> String {
    to_mathml_with_capacity(node, display, 0)
}

/// [`to_mathml`] with a TeX-source-length hint used only to presize the
/// output buffer (`MATHML_CAPACITY_FLOOR + tex_len *
/// MATHML_BYTES_PER_TEX_BYTE` bytes, so the serializer does not walk the
/// realloc-doubling chain for typical formulas). The emitted bytes are
/// identical to [`to_mathml`] for every `(node, display, tex_len)` — buffer
/// capacity is never observable in the output.
#[must_use]
pub fn to_mathml_with_capacity(node: &Node, display: bool, tex_len: usize) -> String {
    let cap = MATHML_CAPACITY_FLOOR + tex_len.saturating_mul(MATHML_BYTES_PER_TEX_BYTE);
    let mut w = Writer::with_capacity(cap, display);
    let display_val = if display { "block" } else { "inline" };
    w.open("math", &[("xmlns", MATHML_NS), ("display", display_val)]);
    let style = if display { Style::Display } else { Style::Text };
    match &node.kind {
        NodeKind::List(items)
            if display
                && items
                    .iter()
                    .any(|n| matches!(n.kind, NodeKind::Linebreak | NodeKind::AlignTab)) =>
        {
            emit_bare_alignment(&mut w, items);
        }
        NodeKind::List(items) => emit_run(&mut w, items, style, None, None),
        _ => emit_node(&mut w, node, style),
    }
    w.close("math");
    w.buf
}

/// Serialize `node` as a MathML element (no outer `<math>` wrapper).
///
/// A top-level [`NodeKind::List`] becomes a single `<mrow>`.
pub fn to_mathml_element(node: &Node) -> String {
    let mut w = Writer::with_capacity(0, true);
    emit_node(&mut w, node, Style::Display);
    w.buf
}

/// A display label uses the same semantic text walk as ordinary mathematics.
/// Its root is an inline text-mode tree rather than a display formula.
pub(crate) fn to_label_mathml(node: &Node) -> String {
    let mut w = Writer::with_capacity(MATHML_CAPACITY_FLOOR, false);
    w.open("math", &[("xmlns", MATHML_NS), ("display", "inline")]);
    emit_node(&mut w, node, Style::Text);
    w.close("math");
    w.buf
}

/// Std-only well-formedness check: balanced tags, quoted attributes, escaped
/// text. Accepts the serializer's output contract (no self-closing tags).
pub fn mathml_well_formed(xml: &str) -> Result<(), String> {
    check_well_formed(xml)
}

struct Writer {
    buf: String,
    /// amsmath's `\if@display` for [`NodeKind::DisplayKern`]: a block
    /// root, or inside a display island.
    in_display: bool,
    text_variant: Option<&'static str>,
    /// The child style already supplied by a MathML script/fraction element.
    /// Passing that style through the semantic walk must not add an absolute
    /// `scriptlevel` wrapper to an otherwise unchanged ordinary child group.
    automatic_style: Option<Style>,
}

impl Writer {
    fn with_capacity(cap: usize, in_display: bool) -> Self {
        Self {
            buf: String::with_capacity(cap),
            in_display,
            text_variant: None,
            automatic_style: None,
        }
    }

    #[inline(always)]
    fn open(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.buf.push('<');
        self.buf.push_str(tag);
        for &(name, value) in attrs {
            self.buf.push(' ');
            self.buf.push_str(name);
            self.buf.push_str("=\"");
            push_escaped(&mut self.buf, value, true);
            self.buf.push('"');
        }
        self.buf.push('>');
    }

    #[inline(always)]
    fn close(&mut self, tag: &str) {
        self.buf.push('<');
        self.buf.push('/');
        self.buf.push_str(tag);
        self.buf.push('>');
    }

    #[inline(always)]
    fn text(&mut self, s: &str) {
        push_escaped(&mut self.buf, s, false);
    }

    #[inline(always)]
    fn char_text(&mut self, ch: char) {
        match ch {
            '&' => self.buf.push_str("&amp;"),
            '<' => self.buf.push_str("&lt;"),
            '>' => self.buf.push_str("&gt;"),
            _ => self.buf.push(ch),
        }
    }
}

#[inline(always)]
fn push_escaped(buf: &mut String, s: &str, attr: bool) {
    if !s
        .as_bytes()
        .iter()
        .any(|&b| b == b'&' || b == b'<' || b == b'>' || (attr && b == b'"'))
    {
        buf.push_str(s);
        return;
    }
    let bytes = s.as_bytes();
    let mut clean_start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' if attr => "&quot;",
            _ => continue,
        };
        if clean_start < i {
            buf.push_str(&s[clean_start..i]);
        }
        buf.push_str(esc);
        clean_start = i + 1;
    }
    if clean_start < s.len() {
        buf.push_str(&s[clean_start..]);
    }
}

fn emit_node(w: &mut Writer, node: &Node, style: Style) {
    match &node.kind {
        NodeKind::List(items) => {
            w.open("mrow", &[]);
            emit_run(w, items, style, None, None);
            w.close("mrow");
        }
        NodeKind::Symbol { ch, class } | NodeKind::AmsSymbol { ch, class, .. } => {
            emit_symbol(w, *ch, *class)
        }
        NodeKind::BigOp { ch, .. } => {
            w.open("mo", &[("movablelimits", "true")]);
            w.char_text(*ch);
            w.close("mo");
        }
        NodeKind::OpName { name, .. } => {
            w.open("mi", &[("mathvariant", "normal")]);
            w.text(name);
            w.close("mi");
        }
        NodeKind::Scripts {
            base,
            sub,
            sup,
            primes,
        } => emit_scripts(
            w,
            base.as_deref(),
            sub.as_deref(),
            sup.as_deref(),
            primes,
            style,
        ),
        NodeKind::Frac { num, den, spec } => emit_frac(w, num, den, *spec, style),
        // TeX's class is spacing, which MathML's renderer chooses itself.
        NodeKind::Classed { body, .. } => emit_node(w, body, style),
        NodeKind::Boxed { body } => {
            w.open("menclose", &[("notation", "box")]);
            w.open("mstyle", &[("displaystyle", "true")]);
            emit_node(w, body, Style::Display);
            w.close("mstyle");
            w.close("menclose");
        }
        NodeKind::CancelTo { target, body } => {
            w.open("msup", &[]);
            w.open("menclose", &[("notation", "updiagonalarrow")]);
            emit_node(w, body, style);
            w.close("menclose");
            emit_child(w, target, style.sup());
            w.close("msup");
        }
        NodeKind::SideSet {
            left,
            right,
            operator,
        } => {
            w.open("mmultiscripts", &[]);
            emit_node(w, operator, style);
            if let Some(side) = right {
                emit_side(w, side, style);
            }
            if let Some(side) = left {
                w.open("mprescripts", &[]);
                w.close("mprescripts");
                emit_side(w, side, style);
            }
            w.close("mmultiscripts");
        }
        NodeKind::Cancel { kind, body } => {
            let notation = match kind {
                CancelKind::Rising => "updiagonalstrike",
                CancelKind::Falling => "downdiagonalstrike",
                CancelKind::Cross => "updiagonalstrike downdiagonalstrike",
            };
            w.open("menclose", &[("notation", notation)]);
            emit_node(w, body, style);
            w.close("menclose");
        }
        NodeKind::Radical { index, radicand } => emit_radical(w, index.as_deref(), radicand, style),
        NodeKind::Accent { accent, base } => emit_accent(w, *accent, base, style),
        NodeKind::LeftRight { left, right, body } => emit_left_right(w, left, right, body, style),
        NodeKind::SizedDelim { delim, .. } => {
            if let Some(ch) = delim.ch {
                w.open("mo", &[]);
                w.char_text(ch);
                w.close("mo");
            }
        }
        NodeKind::Text { body } => emit_text(w, body, None, style),
        NodeKind::TextRun { text, .. } => {
            let variant = w.text_variant;
            open_mtext(w, variant);
            w.text(text);
            w.close("mtext");
        }
        NodeKind::TextEllipsis => {
            let variant = w.text_variant;
            open_mtext(w, variant);
            w.text("...");
            w.close("mtext");
        }
        NodeKind::TextStyled { style: ts, body } => emit_text(w, body, Some(*ts), style),
        NodeKind::MathIsland { body, display } => {
            emit_math_island(w, body, *display, style);
        }
        NodeKind::StyleChange(_)
        | NodeKind::AlignChange(_)
        | NodeKind::SizeChange(_)
        | NodeKind::ColorChange(_)
        | NodeKind::LineSpacing(_) => {
            // Remainder markers only have meaning inside a list walk.
        }
        NodeKind::MathFont { font, body } => {
            w.open("mstyle", &[("mathvariant", math_font_variant(*font))]);
            emit_node(w, body, style);
            w.close("mstyle");
        }
        NodeKind::Phantom { kind, body } => emit_phantom(w, *kind, body, style),
        NodeKind::Stack {
            kind,
            annotation,
            base,
        } => emit_stack(w, *kind, annotation, base, style),
        NodeKind::XArrow {
            mapsto,
            above,
            below,
        } => emit_xarrow(w, *mapsto, above, below.as_deref(), style),
        NodeKind::Space(kind) => emit_space(w, *kind),
        NodeKind::Skip(length) => emit_skip(w, *length),
        NodeKind::DisplayKern {
            display_mu,
            text_mu,
        } => {
            let width = em_from_mu(if w.in_display { *display_mu } else { *text_mu });
            w.open("mspace", &[("width", &width)]);
            w.close("mspace");
        }
        NodeKind::MathChoice { branches } => {
            emit_node(w, &branches[style.choice_index()], style);
        }
        NodeKind::Logo(kind) => {
            let variant = w.text_variant;
            open_mtext(w, variant);
            w.text(logo_text(*kind));
            w.close("mtext");
        }
        NodeKind::Tie => {
            let variant = w.text_variant;
            open_mtext(w, variant);
            w.buf.push('\u{00A0}');
            w.close("mtext");
        }
        NodeKind::Linebreak => {
            w.open("mspace", &[("linebreak", "newline")]);
            w.close("mspace");
        }
        NodeKind::AlignTab => {}
        NodeKind::AlignBlock { lines, .. } => emit_align_block(w, lines, style),
        NodeKind::Environment { name, spec, rows } => {
            emit_environment(w, name, spec.as_deref(), rows, style)
        }
        NodeKind::Fragment(kind) => emit_fragment(w, kind),
    }
}

/// A structural MathML element supplies its child's smaller style itself.
/// Keep the semantic style in step for math choices and text/math islands,
/// while leaving the ordinary element's native sizing and bytes alone.
fn emit_child(w: &mut Writer, node: &Node, style: Style) {
    let outer = w.automatic_style.replace(style);
    emit_node(w, node, style);
    w.automatic_style = outer;
}

fn emit_math_island(w: &mut Writer, body: &[Node], display: bool, style: Style) {
    // A text island resumes its surrounding script size. Outside scripts,
    // $...$ and $$...$$ select text and display style respectively, as in
    // Engine::math_island. Text font declarations do not enter mathematics.
    let inner_style = if style.is_script() {
        style
    } else if display {
        Style::Display
    } else {
        Style::Text
    };
    let outer_display = w.in_display;
    let outer_variant = w.text_variant.take();
    w.in_display |= display;
    w.open("mrow", &[]);
    let style_wrapper = inner_style != style;
    if style_wrapper {
        let displaystyle = if display { "true" } else { "false" };
        w.open("mstyle", &[("displaystyle", displaystyle)]);
    }
    emit_run(w, body, inner_style, None, None);
    if style_wrapper {
        w.close("mstyle");
    }
    w.close("mrow");
    w.in_display = outer_display;
    w.text_variant = outer_variant;
}

fn emit_run(w: &mut Writer, items: &[Node], style: Style, color: Option<&str>, size: Option<f64>) {
    // Remainder markers (`\color`, `\displaystyle`, …) are siblings, not
    // nested groups. Walking them recursively is O(markers) stack frames, so
    // a long run of `\color{red}` would overflow. Fold style in a loop.
    let mut items = items;
    let mut style = style;
    let mut color = color;
    let mut size = size;
    let mut explicit_style = false;
    while !items.is_empty() {
        let marker_at = items.iter().position(|n| is_remainder_marker(&n.kind));
        match marker_at {
            None => {
                emit_styled_siblings(w, items, style, color, size, explicit_style);
                return;
            }
            Some(0) => {
                let Some((first, rest)) = items.split_first() else {
                    return;
                };
                let (next_style, next_color, next_size) =
                    apply_marker(&first.kind, style, color, size);
                explicit_style |= matches!(first.kind, NodeKind::StyleChange(_));
                style = next_style;
                color = next_color;
                size = next_size;
                items = rest;
            }
            Some(k) => {
                emit_styled_siblings(w, &items[..k], style, color, size, explicit_style);
                items = &items[k..];
            }
        }
    }
}

fn is_remainder_marker(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::StyleChange(_)
            | NodeKind::AlignChange(_)
            | NodeKind::SizeChange(_)
            | NodeKind::ColorChange(_)
            | NodeKind::LineSpacing(_)
    )
}

fn apply_marker<'a>(
    kind: &'a NodeKind,
    style: Style,
    color: Option<&'a str>,
    size: Option<f64>,
) -> (Style, Option<&'a str>, Option<f64>) {
    match kind {
        NodeKind::StyleChange(s) => (*s, color, size),
        NodeKind::ColorChange(c) => (style, Some(c.spec.as_str()), size),
        NodeKind::SizeChange(f) => (style, color, Some(*f)),
        NodeKind::AlignChange(_) | NodeKind::LineSpacing(_) => (style, color, size),
        _ => (style, color, size),
    }
}

fn emit_styled_siblings(
    w: &mut Writer,
    items: &[Node],
    style: Style,
    color: Option<&str>,
    size: Option<f64>,
    explicit_style: bool,
) {
    if items.is_empty() {
        return;
    }
    let style_wrapper =
        explicit_style || (style_needs_mstyle(style) && w.automatic_style != Some(style));
    let wrap = color.is_some() || size.is_some() || style_wrapper;
    if wrap {
        let ds = if matches!(style, Style::Display) {
            "true"
        } else {
            "false"
        };
        let sl = match style {
            Style::Display | Style::Text => "0",
            Style::Script => "1",
            Style::ScriptScript => "2",
        };
        // An <mstyle> here carries at most MSTYLE_MAX_ATTRS attributes
        // (displaystyle, scriptlevel, mathcolor, mathsize), so a
        // fixed-capacity stack array + len replaces the old per-group heap
        // Vec, and the mathsize percentage is written digit-by-digit into a
        // stack buffer instead of a format! String.
        let mut pct_buf = [0u8; PERCENT_BUF_LEN];
        let size_val = size.map(|f| write_percent(&mut pct_buf, f));
        let mut attrs: [(&str, &str); MSTYLE_MAX_ATTRS] = [("", ""); MSTYLE_MAX_ATTRS];
        let mut n_attrs = 0usize;
        if style_wrapper {
            attrs[n_attrs] = ("displaystyle", ds);
            n_attrs += 1;
            attrs[n_attrs] = ("scriptlevel", sl);
            n_attrs += 1;
        }
        if let Some(c) = color {
            attrs[n_attrs] = ("mathcolor", c);
            n_attrs += 1;
        }
        if let Some(s) = size_val {
            attrs[n_attrs] = ("mathsize", s);
            n_attrs += 1;
        }
        w.open("mstyle", &attrs[..n_attrs]);
        for n in items {
            emit_node(w, n, style);
        }
        w.close("mstyle");
    } else {
        for n in items {
            emit_node(w, n, style);
        }
    }
}

fn style_needs_mstyle(style: Style) -> bool {
    !matches!(style, Style::Display | Style::Text)
}

/// An `<mstyle>` emitted by `emit_styled_siblings` carries at most four
/// attributes: displaystyle, scriptlevel, mathcolor, mathsize.
const MSTYLE_MAX_ATTRS: usize = 4;

/// Longest possible `mathsize` value: sign + 10 digits + `%` (the clamp
/// bounds the value to `-10000%` = 7 bytes, but the buffer is sized for any
/// i32 so the digit writer cannot overflow).
const PERCENT_BUF_LEN: usize = 12;

/// Write the `mathsize` percentage for a size factor into `buf` and return
/// it as a `&str`, avoiding a per-styled-group `format!` allocation.
/// Byte-identical to the previous `format!("{n}%")` shape where `n` is the
/// rounded, clamped percentage — locked by the
/// `percent_digits_match_format_reference` test.
fn write_percent(buf: &mut [u8; PERCENT_BUF_LEN], factor: f64) -> &str {
    let pct = (factor * 100.0).round();
    let n = if pct.is_finite() {
        pct.clamp(-10_000.0, 10_000.0) as i32
    } else {
        100
    };
    let mut len = 0usize;
    if n < 0 {
        buf[len] = b'-';
        len += 1;
    }
    let mut mag = n.unsigned_abs();
    let mut digits = [0u8; 10];
    let mut nd = 0usize;
    loop {
        digits[nd] = b'0' + (mag % 10) as u8;
        nd += 1;
        mag /= 10;
        if mag == 0 {
            break;
        }
    }
    while nd > 0 {
        nd -= 1;
        buf[len] = digits[nd];
        len += 1;
    }
    buf[len] = b'%';
    len += 1;
    std::str::from_utf8(&buf[..len]).unwrap_or_default()
}

fn emit_symbol(w: &mut Writer, ch: char, class: AtomClass) {
    let tag = symbol_tag(ch, class);
    w.open(tag, &[]);
    w.char_text(ch);
    w.close(tag);
}

fn symbol_tag(ch: char, class: AtomClass) -> &'static str {
    match class {
        AtomClass::Ord if ch.is_ascii_digit() => "mn",
        AtomClass::Ord => "mi",
        AtomClass::Op
        | AtomClass::Bin
        | AtomClass::Rel
        | AtomClass::Open
        | AtomClass::Close
        | AtomClass::Punct
        | AtomClass::Inner => "mo",
    }
}

fn emit_side(w: &mut Writer, side: &Node, style: Style) {
    if let NodeKind::Scripts {
        sub, sup, primes, ..
    } = &side.kind
    {
        if let Some(sub) = sub {
            emit_child(w, sub, style.sup());
        } else {
            w.open("none", &[]);
            w.close("none");
        }
        if sup.is_some() || !primes.is_empty() {
            emit_superscript(w, sup.as_deref(), primes, style.sup());
        } else {
            w.open("none", &[]);
            w.close("none");
        }
    }
}

fn emit_scripts(
    w: &mut Writer,
    base: Option<&Node>,
    sub: Option<&Node>,
    sup: Option<&Node>,
    primes: &[Span],
    style: Style,
) {
    let limits = scripts_as_limits(base, style);
    let has_primes = !primes.is_empty();
    let has_sub = sub.is_some();
    let has_sup = sup.is_some() || has_primes;
    if !has_sub && !has_sup {
        match base {
            Some(b) => emit_node(w, b, style),
            None => {
                w.open("mrow", &[]);
                w.close("mrow");
            }
        }
        return;
    }
    let tag = if limits {
        match (has_sub, has_sup) {
            (true, true) => "munderover",
            (true, false) => "munder",
            (false, true) => "mover",
            (false, false) => "mrow",
        }
    } else {
        match (has_sub, has_sup) {
            (true, true) => "msubsup",
            (true, false) => "msub",
            (false, true) => "msup",
            (false, false) => "mrow",
        }
    };
    w.open(tag, &[]);
    match base {
        Some(b) => emit_node(w, b, style),
        None => {
            w.open("mrow", &[]);
            w.close("mrow");
        }
    }
    if has_sub && let Some(s) = sub {
        emit_child(w, s, style.sup());
    }
    if has_sup {
        emit_superscript(w, sup, primes, style.sup());
    }
    w.close(tag);
}

fn emit_superscript(w: &mut Writer, sup: Option<&Node>, primes: &[Span], style: Style) {
    if primes.is_empty() {
        if let Some(s) = sup {
            emit_child(w, s, style);
        }
        return;
    }
    if sup.is_none() && primes.len() == 1 {
        w.open("mo", &[]);
        w.buf.push('′');
        w.close("mo");
        return;
    }
    w.open("mrow", &[]);
    for _ in primes {
        w.open("mo", &[]);
        w.buf.push('′');
        w.close("mo");
    }
    if let Some(s) = sup {
        emit_child(w, s, style);
    }
    w.close("mrow");
}

#[inline(always)]
fn scripts_as_limits(base: Option<&Node>, style: Style) -> bool {
    let Some(node) = base else {
        return false;
    };
    match &node.kind {
        NodeKind::BigOp {
            limits, integral, ..
        } => match limits {
            Limits::Limits => true,
            Limits::NoLimits => false,
            Limits::Default => !*integral && matches!(style, Style::Display),
        },
        NodeKind::SideSet { operator, .. } => scripts_as_limits(Some(operator), style),
        NodeKind::OpName { limits, .. } => *limits && matches!(style, Style::Display),
        _ => false,
    }
}

fn emit_frac(w: &mut Writer, num: &Node, den: &Node, spec: FracSpec, style: Style) {
    if let Some(st) = spec.forced_style {
        let ds = if matches!(st, Style::Display) {
            "true"
        } else {
            "false"
        };
        w.open("mstyle", &[("displaystyle", ds)]);
        emit_frac_body(w, num, den, spec, st);
        w.close("mstyle");
    } else {
        emit_frac_body(w, num, den, spec, style);
    }
}

fn emit_frac_body(w: &mut Writer, num: &Node, den: &Node, spec: FracSpec, style: Style) {
    if let Some((left, right)) = spec.delims {
        w.open("mrow", &[]);
        emit_fence(w, left);
        emit_mfrac(w, num, den, spec, style);
        emit_fence(w, right);
        w.close("mrow");
    } else {
        emit_mfrac(w, num, den, spec, style);
    }
}

fn emit_mfrac(w: &mut Writer, num: &Node, den: &Node, spec: FracSpec, style: Style) {
    let thickness = match (spec.bar, spec.thickness) {
        (false, _) => Some("0".to_owned()),
        (true, Some(length)) => Some(mathml_length(length)),
        (true, None) => None,
    };
    let numalign = match spec.cfrac {
        Some(LineAlign::Left) => Some("left"),
        Some(LineAlign::Right) => Some("right"),
        _ => None,
    };
    let mut attrs: Vec<(&str, &str)> = Vec::new();
    if let Some(thickness) = &thickness {
        attrs.push(("linethickness", thickness));
    }
    if let Some(numalign) = numalign {
        attrs.push(("numalign", numalign));
    }
    w.open("mfrac", &attrs);
    emit_child(w, num, style.num());
    emit_child(w, den, style.num());
    w.close("mfrac");
}

fn emit_fence(w: &mut Writer, ch: char) {
    w.open("mo", &[("fence", "true"), ("stretchy", "true")]);
    w.char_text(ch);
    w.close("mo");
}

fn emit_radical(w: &mut Writer, index: Option<&Node>, radicand: &Node, style: Style) {
    if let Some(ix) = index {
        w.open("mroot", &[]);
        emit_node(w, radicand, style);
        emit_child(w, ix, Style::ScriptScript);
        w.close("mroot");
    } else {
        w.open("msqrt", &[]);
        emit_node(w, radicand, style);
        w.close("msqrt");
    }
}

fn emit_accent(w: &mut Writer, accent: AccentKind, base: &Node, style: Style) {
    let tag = if accent.is_over() { "mover" } else { "munder" };
    let stretchy = matches!(
        accent,
        AccentKind::WideHat
            | AccentKind::WideTilde
            | AccentKind::OverLine
            | AccentKind::UnderLine
            | AccentKind::OverBrace
            | AccentKind::UnderBrace
            | AccentKind::OverRightArrow
            | AccentKind::OverLeftArrow
    );
    w.open(tag, &[]);
    emit_node(w, base, style);
    if stretchy {
        w.open("mo", &[("stretchy", "true")]);
    } else {
        w.open("mo", &[]);
    }
    w.text(accent_char(accent));
    w.close("mo");
    w.close(tag);
}

#[inline(always)]
fn accent_char(kind: AccentKind) -> &'static str {
    match kind {
        AccentKind::Hat | AccentKind::WideHat => "\u{02C6}",
        AccentKind::Check => "\u{02C7}",
        AccentKind::Tilde | AccentKind::WideTilde => "\u{02DC}",
        AccentKind::Acute => "\u{00B4}",
        AccentKind::Grave => "`",
        AccentKind::Dot => "\u{02D9}",
        AccentKind::Ddot => "\u{00A8}",
        AccentKind::Breve => "\u{02D8}",
        AccentKind::Bar => "\u{00AF}",
        AccentKind::Vec | AccentKind::OverRightArrow => "\u{2192}",
        AccentKind::Dddot => "\u{20DB}",
        AccentKind::Ddddot => "\u{20DC}",
        AccentKind::Ring => "\u{02DA}",
        AccentKind::OverLine => "\u{203E}",
        AccentKind::UnderLine => "_",
        AccentKind::OverBrace => "\u{23DE}",
        AccentKind::UnderBrace => "\u{23DF}",
        AccentKind::OverLeftArrow => "\u{2190}",
    }
}

fn emit_left_right(w: &mut Writer, left: &Delim, right: &Delim, body: &[Node], style: Style) {
    w.open("mrow", &[]);
    if let Some(ch) = left.ch {
        emit_fence(w, ch);
    }
    emit_run(w, body, style, None, None);
    if let Some(ch) = right.ch {
        emit_fence(w, ch);
    }
    w.close("mrow");
}

/// Only literal text, unstyled groups, logos and ties may be folded into one
/// token. Math islands, styling, declarations and explicit spacing must keep
/// their own nodes: flattening those changes or drops authored mathematics.
fn plain_text_only(body: &[Node]) -> bool {
    body.iter().all(|node| match &node.kind {
        NodeKind::TextRun { .. }
        | NodeKind::TextEllipsis
        | NodeKind::Symbol { .. }
        | NodeKind::AmsSymbol { .. }
        | NodeKind::Logo(_)
        | NodeKind::Tie => true,
        NodeKind::List(items) | NodeKind::Text { body: items } => plain_text_only(items),
        _ => false,
    })
}

/// Called only after `plain_text_only` has admitted the complete subtree.
fn collect_plain_text(w: &mut Writer, body: &[Node]) {
    for n in body {
        match &n.kind {
            NodeKind::TextRun { text, .. } => w.text(text),
            NodeKind::TextEllipsis => w.text("..."),
            NodeKind::Symbol { ch, .. } | NodeKind::AmsSymbol { ch, .. } => w.char_text(*ch),
            NodeKind::List(items) | NodeKind::Text { body: items } => {
                collect_plain_text(w, items);
            }
            NodeKind::Logo(kind) => w.text(logo_text(*kind)),
            NodeKind::Tie => w.buf.push('\u{00A0}'),
            _ => {}
        }
    }
}

fn text_variant(style: TextStyle) -> &'static str {
    match style {
        TextStyle::Bold => "bold",
        TextStyle::Emph | TextStyle::Italic => "italic",
        TextStyle::Underline | TextStyle::Roman => "normal",
        TextStyle::Typewriter => "monospace",
        TextStyle::SansSerif => "sans-serif",
    }
}

fn open_mtext(w: &mut Writer, variant: Option<&str>) {
    if let Some(variant) = variant {
        w.open("mtext", &[("mathvariant", variant)]);
    } else {
        w.open("mtext", &[]);
    }
}

/// Text styling applies to text runs, while an explicit `$...$` island
/// resumes ordinary mathematical alphabets, matching the layout engine.
/// Plain text keeps its compact, byte-compatible single `mtext` spelling.
fn emit_text(w: &mut Writer, body: &[Node], style: Option<TextStyle>, math_style: Style) {
    let underline = style == Some(TextStyle::Underline);
    // Underline is an accent, not a new face. Keep the surrounding text
    // face (the arrow branch's inherited-underline fix) and draw the line
    // with the canonical munder accent.
    let variant = if underline {
        Some(w.text_variant.unwrap_or("normal"))
    } else {
        style.map(text_variant).or(w.text_variant)
    };
    if !underline && plain_text_only(body) {
        open_mtext(w, variant);
        collect_plain_text(w, body);
        w.close("mtext");
        return;
    }
    let outer_variant = w.text_variant;
    w.text_variant = variant;
    if underline {
        w.open("munder", &[("accentunder", "true")]);
    }
    w.open("mrow", &[]);
    emit_run(w, body, math_style, None, None);
    w.close("mrow");
    if underline {
        w.open("mo", &[("stretchy", "true")]);
        w.text("_");
        w.close("mo");
        w.close("munder");
    }
    w.text_variant = outer_variant;
}

fn math_font_variant(font: MathFont) -> &'static str {
    match font {
        MathFont::Blackboard => "double-struck",
        MathFont::Calligraphic | MathFont::Script => "script",
        MathFont::Fraktur => "fraktur",
        MathFont::Roman => "normal",
        MathFont::Bold => "bold",
        MathFont::BoldItalic => "bold-italic",
        MathFont::SansSerif => "sans-serif",
        MathFont::Typewriter => "monospace",
        MathFont::Italic => "italic",
    }
}

fn emit_phantom(w: &mut Writer, kind: PhantomKind, body: &Node, style: Style) {
    match kind {
        PhantomKind::Full => {
            w.open("mphantom", &[]);
            emit_node(w, body, style);
            w.close("mphantom");
        }
        PhantomKind::Horizontal => {
            w.open("mpadded", &[("height", "0"), ("depth", "0")]);
            w.open("mphantom", &[]);
            emit_node(w, body, style);
            w.close("mphantom");
            w.close("mpadded");
        }
        PhantomKind::Vertical => {
            w.open("mpadded", &[("width", "0")]);
            w.open("mphantom", &[]);
            emit_node(w, body, style);
            w.close("mphantom");
            w.close("mpadded");
        }
    }
}

fn emit_stack(w: &mut Writer, kind: StackKind, annotation: &Node, base: &Node, style: Style) {
    let tag = match kind {
        StackKind::Stackrel | StackKind::Overset => "mover",
        StackKind::Underset => "munder",
    };
    w.open(tag, &[]);
    emit_node(w, base, style);
    emit_child(w, annotation, style.sup());
    w.close(tag);
}

fn emit_xarrow(w: &mut Writer, mapsto: bool, above: &Node, below: Option<&Node>, style: Style) {
    let arrow = if mapsto { "\u{21A6}" } else { "\u{2192}" };
    let tag = if below.is_some() {
        "munderover"
    } else {
        "mover"
    };
    w.open(tag, &[]);
    w.open("mo", &[("stretchy", "true")]);
    w.text(arrow);
    w.close("mo");
    if let Some(b) = below {
        emit_child(w, b, style.sup());
    }
    emit_child(w, above, style.sup());
    w.close(tag);
}

const fn logo_text(kind: LogoKind) -> &'static str {
    match kind {
        LogoKind::TeX => "TeX",
        LogoKind::LaTeX => "LaTeX",
    }
}

/// `\hspace` as an `mspace` in MathML's own units: points for a fixed
/// length, `em` and `ex` as written.
fn emit_skip(w: &mut Writer, length: Length) {
    let width = mathml_length(length);
    w.open("mspace", &[("width", &width)]);
    w.close("mspace");
}

/// A [`Length`] in MathML's own units, to the thousandth.
fn mathml_length(length: Length) -> String {
    #[allow(clippy::cast_precision_loss)]
    let value = length.sp as f64 / 65536.0;
    let unit = match length.unit {
        LengthUnit::Fixed => "pt",
        LengthUnit::Em => "em",
        LengthUnit::Ex => "ex",
    };
    format!("{}{unit}", (value * 1000.0).round() / 1000.0)
}

fn emit_space(w: &mut Writer, kind: SpaceKind) {
    let width = em_from_mu(kind.mu());
    w.open("mspace", &[("width", &width)]);
    w.close("mspace");
}

fn em_from_mu(mu: i32) -> String {
    // width = mu/18 em, rounded to thousandths.
    let sign = if mu < 0 { -1 } else { 1 };
    let milli = if mu == 0 {
        0
    } else {
        (mu * 1000 + 9 * sign) / 18
    };
    let mut s = String::new();
    if milli < 0 {
        s.push('-');
    }
    let abs = milli.unsigned_abs();
    let whole = abs / 1000;
    let frac = abs % 1000;
    s.push_str(&whole.to_string());
    if frac != 0 {
        s.push('.');
        if frac < 100 {
            s.push('0');
        }
        if frac < 10 {
            s.push('0');
        }
        s.push_str(&frac.to_string());
        while s.ends_with('0') && s.contains('.') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s.push_str("em");
    s
}

fn emit_environment(
    w: &mut Writer,
    name: &str,
    spec: Option<&str>,
    rows: &[Vec<Node>],
    style: Style,
) {
    if name == "multline*" {
        emit_multline(w, rows, style);
        return;
    }
    if matches!(name, "alignedat" | "alignat*" | "split") {
        let outer_display = w.in_display;
        w.in_display |= name == "alignat*";
        emit_paired_alignment(w, rows);
        w.in_display = outer_display;
        return;
    }
    let fences = env_fences(name);
    let columnalign = env_columnalign(name, spec, column_count(rows));
    if let Some((left, right)) = fences {
        w.open("mrow", &[]);
        if let Some(ch) = left {
            emit_fence(w, ch);
        }
        emit_table(w, rows, columnalign.as_deref(), style);
        if let Some(ch) = right {
            emit_fence(w, ch);
        }
        w.close("mrow");
    } else {
        emit_table(w, rows, columnalign.as_deref(), style);
    }
}

/// The outer TeX display accepts alignment rows without an enclosing environment.
/// Split only the root list. A nested grid or grouped declaration remains a
/// single cell item, and each cell starts with fresh style and color scope.
fn emit_bare_alignment(w: &mut Writer, items: &[Node]) {
    let items = match items.split_last() {
        Some((
            Node {
                kind: NodeKind::Linebreak,
                ..
            },
            rest,
        )) => rest,
        _ => items,
    };
    w.open(
        "mtable",
        &[
            ("displaystyle", "true"),
            ("columnspacing", "0em"),
            ("rowspacing", "0.3em"),
            ("style", "border-spacing:0"),
        ],
    );
    for row in items.split(|n| matches!(n.kind, NodeKind::Linebreak)) {
        w.open("mtr", &[]);
        // Missing trailing cells are implicit in MathML. Rectangularizing a
        // wide row followed by many short ones would amplify sparse input.
        for (column, cell) in row
            .split(|n| matches!(n.kind, NodeKind::AlignTab))
            .enumerate()
        {
            let (align, css) = match column {
                0 => ("right", "text-align:right;padding:0.15em 0"),
                n if n % 2 == 1 => ("left", "text-align:left;padding:0.15em 0"),
                _ => ("right", "text-align:right;padding:0.15em 0 0.15em 1em"),
            };
            w.open("mtd", &[("columnalign", align), ("style", css)]);
            w.open("mrow", &[]);
            if column % 2 == 1 {
                // An empty Ord before a leading relation preserves infix spacing.
                w.open("mrow", &[]);
                w.close("mrow");
            }
            emit_run(w, cell, Style::Display, None, None);
            w.close("mrow");
            w.close("mtd");
        }
        w.close("mtr");
    }
    w.close("mtable");
}

/// Keep the new zero-gap grids separate so existing environments retain their
/// serialized bytes. Legacy MathML attributes and CSS agree for EPUB readers
/// and MathML Core browsers, including each cell's horizontal padding.
fn emit_paired_alignment(w: &mut Writer, rows: &[Vec<Node>]) {
    let width = column_count(rows);
    let align = (0..width.max(1))
        .map(|column| {
            if column.is_multiple_of(2) {
                "right"
            } else {
                "left"
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    w.open("mstyle", &[("displaystyle", "true"), ("scriptlevel", "0")]);
    w.open(
        "mtable",
        &[
            ("columnalign", &align),
            ("columnspacing", "0em"),
            ("rowspacing", "0.3em"),
            ("style", "border-spacing:0"),
        ],
    );
    for row in rows {
        w.open("mtr", &[]);
        for column in 0..width {
            let (align, style) = if column.is_multiple_of(2) {
                ("right", "text-align:right;padding:0.15em 0")
            } else {
                ("left", "text-align:left;padding:0.15em 0")
            };
            w.open("mtd", &[("columnalign", align), ("style", style)]);
            if let Some(cell) = row.get(column) {
                if column % 2 == 1 {
                    // The native grid opens a right-hand cell with an empty
                    // Ord atom. Its semantic counterpart keeps a leading
                    // relation/operator in the infix position here too.
                    w.open("mrow", &[]);
                    w.open("mrow", &[]);
                    w.close("mrow");
                    if let NodeKind::List(items) = &cell.kind {
                        emit_run(w, items, Style::Display, None, None);
                    } else {
                        emit_node(w, cell, Style::Display);
                    }
                    w.close("mrow");
                } else {
                    emit_node(w, cell, Style::Display);
                }
            }
            w.close("mtd");
        }
        w.close("mtr");
    }
    w.close("mtable");
    w.close("mstyle");
}

fn emit_multline(w: &mut Writer, rows: &[Vec<Node>], style: Style) {
    w.open(
        "mtable",
        &[
            ("width", "100%"),
            ("columnspacing", "0em"),
            ("rowspacing", "0.3em"),
            ("displaystyle", "true"),
            // MathML Core uses CSS tables rather than the legacy width and
            // alignment attributes; keep both spellings for EPUB readers.
            ("style", "width:100%;border-spacing:0"),
        ],
    );
    for (i, row) in rows.iter().enumerate() {
        let align = if rows.len() == 1 || (i > 0 && i + 1 < rows.len()) {
            "center"
        } else if i == 0 {
            "left"
        } else {
            "right"
        };
        w.open("mtr", &[]);
        let cell_style = format!("text-align:{align};padding:0.15em 0");
        w.open("mtd", &[("columnalign", align), ("style", &cell_style)]);
        w.open("mspace", &[("width", "1em")]);
        w.close("mspace");
        for cell in row {
            emit_node(w, cell, style);
        }
        w.open("mspace", &[("width", "1em")]);
        w.close("mspace");
        w.close("mtd");
        w.close("mtr");
    }
    w.close("mtable");
}

#[inline(always)]
fn env_fences(name: &str) -> Option<(Option<char>, Option<char>)> {
    match name {
        "pmatrix" => Some((Some('('), Some(')'))),
        "bmatrix" => Some((Some('['), Some(']'))),
        "Bmatrix" => Some((Some('{'), Some('}'))),
        "vmatrix" => Some((Some('|'), Some('|'))),
        "Vmatrix" => Some((Some('\u{2016}'), Some('\u{2016}'))),
        "cases" => Some((Some('{'), None)),
        _ => None,
    }
}

fn column_count(rows: &[Vec<Node>]) -> usize {
    rows.iter().map(Vec::len).max().unwrap_or(0)
}

fn env_columnalign(name: &str, spec: Option<&str>, cols: usize) -> Option<String> {
    if let Some(spec) = spec {
        let mut parts = Vec::new();
        for ch in spec.chars() {
            match ch {
                'l' => parts.push("left"),
                'r' => parts.push("right"),
                'c' => parts.push("center"),
                _ => {}
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(" "));
        }
    }
    match name {
        "align*" | "aligned" => {
            if cols == 0 {
                return None;
            }
            let mut parts = Vec::with_capacity(cols);
            for i in 0..cols {
                parts.push(if i % 2 == 0 { "right" } else { "left" });
            }
            Some(parts.join(" "))
        }
        "cases" => Some("left left".to_owned()),
        _ => None,
    }
}

fn emit_align_block(w: &mut Writer, lines: &[Node], style: Style) {
    w.open("mtable", &[]);
    for line in lines {
        w.open("mtr", &[]);
        w.open("mtd", &[]);
        emit_node(w, line, style);
        w.close("mtd");
        w.close("mtr");
    }
    w.close("mtable");
}

fn emit_table(w: &mut Writer, rows: &[Vec<Node>], columnalign: Option<&str>, style: Style) {
    if let Some(align) = columnalign {
        w.open("mtable", &[("columnalign", align)]);
    } else {
        w.open("mtable", &[]);
    }
    let width = column_count(rows);
    for row in rows {
        w.open("mtr", &[]);
        for i in 0..width {
            w.open("mtd", &[]);
            if let Some(cell) = row.get(i) {
                emit_node(w, cell, style);
            }
            w.close("mtd");
        }
        w.close("mtr");
    }
    w.close("mtable");
}

fn emit_fragment(w: &mut Writer, kind: &FragmentKind) {
    match kind {
        FragmentKind::UnmatchedClose | FragmentKind::RedundantMathShift => {}
        FragmentKind::StrayRight(delim) => {
            if let Some(ch) = delim.ch {
                emit_fence(w, ch);
            }
        }
    }
}

fn check_well_formed(xml: &str) -> Result<(), String> {
    let bytes = xml.as_bytes();
    let mut i = 0;
    let mut stack: Vec<(String, usize)> = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = i;
            i += 1;
            if i >= bytes.len() {
                return Err("truncated tag".to_owned());
            }
            if bytes[i] == b'/' {
                i += 1;
                let name = read_name(bytes, &mut i)?;
                skip_ws(bytes, &mut i);
                if bytes.get(i).copied() != Some(b'>') {
                    return Err(format!("malformed close tag at {start}"));
                }
                i += 1;
                match stack.pop() {
                    Some((open, _)) if open == name => {}
                    Some((open, at)) => {
                        return Err(format!(
                            "close </{name}> at {start} does not match <{open}> opened at {at}"
                        ));
                    }
                    None => return Err(format!("unmatched close </{name}> at {start}")),
                }
            } else {
                let name = read_name(bytes, &mut i)?;
                read_attrs(bytes, &mut i)?;
                if bytes.get(i).copied() == Some(b'/') {
                    return Err(format!(
                        "self-closing tag <{name}/> at {start} is forbidden"
                    ));
                }
                if bytes.get(i).copied() != Some(b'>') {
                    return Err(format!("unterminated open tag <{name}> at {start}"));
                }
                i += 1;
                stack.push((name, start));
            }
        } else {
            // Text: reject raw '<' (handled) and bare '&'.
            if bytes[i] == b'&' {
                i += 1;
                consume_entity(bytes, &mut i)?;
            } else {
                i += 1;
            }
        }
    }
    if let Some((open, at)) = stack.last() {
        return Err(format!("unclosed <{open}> opened at {at}"));
    }
    Ok(())
}

fn read_name(bytes: &[u8], i: &mut usize) -> Result<String, String> {
    let start = *i;
    if *i >= bytes.len() || !bytes[*i].is_ascii_alphabetic() {
        return Err(format!("expected tag name at {start}"));
    }
    *i += 1;
    while *i < bytes.len() && (bytes[*i].is_ascii_alphanumeric() || bytes[*i] == b'-') {
        *i += 1;
    }
    let name = core::str::from_utf8(&bytes[start..*i]).map_err(|_| "non-utf8 tag name")?;
    Ok(name.to_owned())
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn read_attrs(bytes: &[u8], i: &mut usize) -> Result<(), String> {
    loop {
        skip_ws(bytes, i);
        if *i >= bytes.len() {
            return Err("truncated attributes".to_owned());
        }
        match bytes[*i] {
            b'>' | b'/' => return Ok(()),
            b'a'..=b'z' | b'A'..=b'Z' => {
                let _ = read_name(bytes, i)?;
                skip_ws(bytes, i);
                if bytes.get(*i).copied() != Some(b'=') {
                    return Err("attribute missing '='".to_owned());
                }
                *i += 1;
                skip_ws(bytes, i);
                if bytes.get(*i).copied() != Some(b'"') {
                    return Err("attribute value must be double-quoted".to_owned());
                }
                *i += 1;
                while *i < bytes.len() && bytes[*i] != b'"' {
                    if bytes[*i] == b'&' {
                        *i += 1;
                        consume_entity(bytes, i)?;
                    } else if bytes[*i] == b'<' {
                        return Err("raw '<' in attribute".to_owned());
                    } else {
                        *i += 1;
                    }
                }
                if bytes.get(*i).copied() != Some(b'"') {
                    return Err("unterminated attribute value".to_owned());
                }
                *i += 1;
            }
            _ => return Err(format!("unexpected byte 0x{:02x} in tag", bytes[*i])),
        }
    }
}

fn consume_entity(bytes: &[u8], i: &mut usize) -> Result<(), String> {
    let start = *i;
    if bytes.get(*i).copied() == Some(b'#') {
        *i += 1;
        let hex = bytes.get(*i).copied() == Some(b'x') || bytes.get(*i).copied() == Some(b'X');
        if hex {
            *i += 1;
        }
        let digit_start = *i;
        while *i < bytes.len() {
            let b = bytes[*i];
            let ok = if hex {
                b.is_ascii_hexdigit()
            } else {
                b.is_ascii_digit()
            };
            if !ok {
                break;
            }
            *i += 1;
        }
        if *i == digit_start {
            return Err("empty numeric entity".to_owned());
        }
    } else {
        while *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
            *i += 1;
        }
        if *i == start {
            return Err("bare '&'".to_owned());
        }
    }
    if bytes.get(*i).copied() != Some(b';') {
        return Err("entity missing ';'".to_owned());
    }
    *i += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PERCENT_BUF_LEN, em_from_mu, write_percent};

    #[test]
    fn em_from_mu_thousandths() {
        assert_eq!(em_from_mu(3), "0.167em");
        assert_eq!(em_from_mu(18), "1em");
        assert_eq!(em_from_mu(-3), "-0.167em");
        assert_eq!(em_from_mu(0), "0em");
    }

    /// The pre-R1 reference implementation: the old `percent_size` body
    /// (`format!`-based). `write_percent` must reproduce it byte-for-byte.
    fn percent_size_ref(factor: f64) -> String {
        let pct = (factor * 100.0).round();
        let n = if pct.is_finite() {
            pct.clamp(-10_000.0, 10_000.0) as i32
        } else {
            100
        };
        format!("{n}%")
    }

    #[test]
    fn percent_digits_match_format_reference() {
        let mut buf = [0u8; PERCENT_BUF_LEN];
        // Dense sweep over the clamping range (factor 100 -> pct 10_000) and
        // beyond it on both sides; 0.0173 steps avoid landing only on
        // representable round numbers.
        let mut factors: Vec<f64> = Vec::new();
        let mut f = -300.0;
        while f <= 300.0 {
            factors.push(f);
            f += 0.0173;
        }
        factors.extend([
            -0.0,
            0.0,
            0.004_999,
            0.005,
            0.494_999,
            0.495,
            0.994_999,
            0.995,
            1.0,
            9.995,
            10.0,
            99.995,
            100.0,
            1e3,
            1e5,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN,
            f64::MAX,
        ]);
        for f in factors {
            assert_eq!(
                write_percent(&mut buf, f),
                percent_size_ref(f),
                "factor {f}"
            );
        }
        // Exact clamp corners and the zero/ten-thousand boundaries.
        for f in [-100.0, 100.0, -100.0 - 1e-9, 100.0 + 1e-9, 0.0, 10.0, -10.0] {
            assert_eq!(
                write_percent(&mut buf, f),
                percent_size_ref(f),
                "clamp corner {f}"
            );
        }
        // Spot-check the literal byte shapes.
        assert_eq!(write_percent(&mut buf, 0.0), "0%");
        assert_eq!(write_percent(&mut buf, 0.5), "50%");
        assert_eq!(write_percent(&mut buf, 1.0), "100%");
        assert_eq!(write_percent(&mut buf, 2.074), "207%");
        assert_eq!(write_percent(&mut buf, 100.0), "10000%");
        assert_eq!(write_percent(&mut buf, -0.8), "-80%");
        assert_eq!(write_percent(&mut buf, f64::NAN), "100%");
    }
}
