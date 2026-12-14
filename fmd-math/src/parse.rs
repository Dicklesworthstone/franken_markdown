//! The parser: token stream → [`Node`] tree, spans on every node.
//!
//! Two entries, one grammar. [`parse`](crate::parse) reads a whole string as
//! mathematics (the `Tex` surface: `&` and `\\` are legal at the top level
//! because the Reference wraps whole strings in an `align*`-class
//! environment). [`parse_text`](crate::parse_text) reads the TexText
//! contract: a text mainland with `$…$` math islands, `\textbf`/`\emph`/
//! `\underline` styling, and the escape set.
//!
//! Error doctrine: every failure is a precise, named [`MathError`] — an
//! unknown or tier-2 construct reports its construct-table name, a
//! structural fault reports what and where — and arbitrary input can never
//! hang, recurse unboundedly, or produce garbage (the depth guard bounds
//! nesting; the chaos suite locks the never-panic property).

use crate::atom::{char_class, intrinsic_class};
use crate::commands::{self, Cmd, Dots};
use crate::error::{BudgetKind, Budgets, MathError};
use crate::node::{
    AccentKind, CancelKind, ColorSpec, Delim, FracSpec, FragmentKind, Length, Limits, LineAlign,
    Node, NodeKind, SpaceKind, Span, TextStyle,
};
use crate::style::Style;
use crate::token::{Tok, TokKind, lex};

/// Nesting depth bound ([`BudgetKind::Nesting`]): groups, arguments,
/// `\left…\right`, environments, and islands all descend one level. Real formulas in the G0-4 corpus stay
/// in single digits; the bound exists so hostile input errors cleanly
/// instead of exhausting the stack. Measured 2026-10-26 in an unoptimized
/// build, where the parser's frames are largest: the chaos suite's
/// adversarial shapes need between 1.25 and 1.5 MB at this bound, against
/// the 2 MiB test-thread stack. An unoptimized frame holds every match
/// arm's temporaries, so a large arm of a recursive function (`math_list`,
/// `math_control_word`, `command_node`) belongs in a function of its own;
/// before `command_node`'s largest arms moved out, the same inputs needed
/// more than 2.06 MB.
///
/// Layout recurses at the same depth and follows the same rule
/// (`Engine::lay_node`, `line`, `environment`). Measured 2026-10-29 per
/// construct at this bound (`\left(`, `matrix`, `\sqrt`, `\frac`,
/// `\overbrace`, nested `\text{$…$}`): parse plus layout needs at most
/// 1.5 MiB unoptimized. Before `lay_node`'s arms moved out, 64 nested
/// `matrix` environments needed 3.5 MiB unoptimized (0.65 MiB optimized)
/// and aborted a 2 MiB thread (franken_manim fm-fmd-math-fuzz-budgets-k8fe).
/// `tests/chaos.rs` lays out every construct at the bound on a test thread.
pub(crate) const MAX_DEPTH: usize = 64;

/// The shared empty macro set (the plain entry points still run the
/// expansion pass, so inline `\newcommand` definitions work everywhere).
pub(crate) fn empty_macros() -> &'static crate::macros::MacroSet {
    static EMPTY: std::sync::OnceLock<crate::macros::MacroSet> = std::sync::OnceLock::new();
    EMPTY.get_or_init(crate::macros::MacroSet::new)
}

/// The input budget ([`BudgetKind::InputBytes`]): a string longer than
/// `max_input_bytes` is refused before it is lexed, pointing at the last
/// character boundary inside the budget.
fn check_input_budget(source: &str, max_input_bytes: usize) -> Result<(), MathError> {
    if source.len() <= max_input_bytes {
        return Ok(());
    }
    let mut at = max_input_bytes;
    while !source.is_char_boundary(at) {
        at -= 1;
    }
    Err(MathError::Budget {
        kind: BudgetKind::InputBytes,
        limit: max_input_bytes,
        at,
    })
}

/// Parse a whole source string as mathematics.
pub(crate) fn parse_math(source: &str) -> Result<Node, MathError> {
    parse_math_with(source, empty_macros(), Budgets::DEFAULT.max_input_bytes)
}

/// Parse mathematics against a macro set (a preamble pack and/or caller
/// definitions), expanding at the token level before the grammar runs.
pub(crate) fn parse_math_with<'s>(
    source: &'s str,
    macros: &'s crate::macros::MacroSet,
    max_input_bytes: usize,
) -> Result<Node, MathError> {
    parse_math_context(source, macros, max_input_bytes, false).map(|display| display.body)
}

pub(crate) fn parse_display_with(
    source: &str,
    max_input_bytes: usize,
) -> Result<crate::DisplayFormula, MathError> {
    parse_math_context(source, empty_macros(), max_input_bytes, true)
}

fn parse_math_context<'s>(
    source: &'s str,
    macros: &'s crate::macros::MacroSet,
    max_input_bytes: usize,
    display_tags: bool,
) -> Result<crate::DisplayFormula, MathError> {
    check_input_budget(source, max_input_bytes)?;
    let toks = crate::macros::expand(lex(source), macros, source.len())?;
    let mut parser = Parser::with_tokens(source, toks);
    parser.ligatures = macros.ligatures();
    parser.physics = macros.physics();
    parser.display_tags = display_tags;
    let (items, reason) = parser.math_list(Stops {
        top: true,
        ..Stops::default()
    })?;
    match reason {
        Reason::EndOfInput => {
            if let Some(span) = parser.display_multline
                && !matches!(items.as_slice(), [Node { kind: NodeKind::Environment { name, .. }, .. }] if name == "multline*")
            {
                return Err(MathError::Malformed {
                    what: "multline* must be the complete body of a standalone display".to_owned(),
                    at: span.start,
                });
            }
            Ok(crate::DisplayFormula {
                body: Node::new(NodeKind::List(items), Span::new(0, source.len())),
                tag: parser.display_tag,
            })
        }
        Reason::EndGroup(span) => Err(MathError::Malformed {
            what: "unmatched '}'".to_owned(),
            at: span.start,
        }),
        Reason::MathShift(span) => Err(MathError::Malformed {
            what: "'$' may not appear inside mathematics (write \\$ for a dollar sign)".to_owned(),
            at: span.start,
        }),
        Reason::Right(span) => Err(MathError::Malformed {
            what: "\\right without a matching \\left".to_owned(),
            at: span.start,
        }),
        Reason::CellTab(span)
        | Reason::CellBreak(span)
        | Reason::BracketClose(span)
        | Reason::ParenClose(span) => Err(MathError::Malformed {
            what: "internal: unexpected list stop".to_owned(),
            at: span.start,
        }),
        Reason::EnvEnd { span, .. } => Err(MathError::Malformed {
            what: "\\end without a matching \\begin".to_owned(),
            at: span.start,
        }),
    }
}

/// Parse a whole source string under the TexText contract.
pub(crate) fn parse_text_mode(source: &str) -> Result<Node, MathError> {
    parse_text_mode_with(source, empty_macros(), Budgets::DEFAULT.max_input_bytes)
}

/// Parse a TexText-contract string against a macro set.
pub(crate) fn parse_text_mode_with<'s>(
    source: &'s str,
    macros: &'s crate::macros::MacroSet,
    max_input_bytes: usize,
) -> Result<Node, MathError> {
    check_input_budget(source, max_input_bytes)?;
    let toks = crate::macros::expand(lex(source), macros, source.len())?;
    let mut parser = Parser::with_tokens(source, toks);
    parser.ligatures = macros.ligatures();
    parser.physics = macros.physics();
    let (items, reason) = parser.text_list(false, false, true)?;
    match reason {
        Reason::EndOfInput => Ok(Node::new(NodeKind::List(items), Span::new(0, source.len()))),
        Reason::EndGroup(span) => Err(MathError::Malformed {
            what: "unmatched '}'".to_owned(),
            at: span.start,
        }),
        other => Err(MathError::Malformed {
            what: "internal: unexpected text-list stop".to_owned(),
            at: other.span().start,
        }),
    }
}

/// Which tokens end the current list.
#[derive(Clone, Copy, Default)]
struct Stops {
    /// This is the outermost list of a source string: tolerate structural
    /// fragments (per-argument `SingleStringTex` semantics — an unmatched
    /// `}` or a stray `\right` marks a piece of a balanced whole).
    top: bool,
    /// `\right` closes the list (`\left` bodies).
    right: bool,
    /// `&`, `\\`, and `\end` close the list (environment cells).
    env: bool,
    /// `]` closes the list (`\sqrt[…]` indices).
    bracket: bool,
    /// A `)` that closes no `(` of this list closes it (physics' delimited
    /// arguments, which xparse nests).
    paren: bool,
}

/// Why a list ended.
#[derive(Clone, Debug)]
enum Reason {
    EndOfInput,
    EndGroup(Span),
    Right(Span),
    MathShift(Span),
    CellTab(Span),
    CellBreak(Span),
    BracketClose(Span),
    ParenClose(Span),
    EnvEnd { name: String, span: Span },
}

impl Reason {
    fn span(&self) -> Span {
        match self {
            Self::EndOfInput => Span::new(usize::MAX, usize::MAX),
            Self::EndGroup(s)
            | Self::Right(s)
            | Self::MathShift(s)
            | Self::CellTab(s)
            | Self::CellBreak(s)
            | Self::BracketClose(s)
            | Self::ParenClose(s) => *s,
            Self::EnvEnd { span, .. } => *span,
        }
    }
}

/// The span covering a list, with a zero-width fallback position for empty
/// lists.
fn list_span(items: &[Node], fallback: usize) -> Span {
    match (items.first(), items.last()) {
        (Some(first), Some(last)) => first.span.union(last.span),
        _ => Span::new(fallback, fallback),
    }
}

/// Map a direct math-mode character to its math codepoint (the G0-3
/// ratification's char→math-codepoint table: hyphen is a minus sign,
/// asterisk an operator).
#[inline(always)]
const fn map_math_char(ch: char) -> char {
    match ch {
        '-' => '−',
        '*' => '∗',
        _ => ch,
    }
}

struct Parser<'s> {
    src: &'s str,
    toks: Vec<Tok<'s>>,
    pos: usize,
    depth: usize,
    /// Text mode sets TeX's font ligatures (`MacroSet::ligatures`).
    ligatures: bool,
    /// The physics package's function arguments apply (`MacroSet::physics`).
    physics: bool,
    /// Only the standalone display entry point admits one top-level label.
    display_tags: bool,
    display_tag: Option<Node>,
    /// A width-dependent multline must remain the complete display body,
    /// including after scripts or infix fractions have wrapped their bases.
    display_multline: Option<Span>,
    /// Boxed text (`\text`, `\underline`, cancel) refuses display
    /// environments. `$$` still opens a display island, which is how
    /// canonical math inside `\text` selects display style.
    restricted_text: bool,
    /// Token indices of the delimiters closing the physics arguments being
    /// parsed. xparse consumes them, so `\argclose` follows the argument
    /// instead and amsmath's dots see no closing delimiter.
    argument_closes: Vec<usize>,
    /// Per token: a physics argument opening there was parsed and did not
    /// close. A retry reads the same tokens and fails the same way, so it is
    /// not repeated: without this, each unclosed `\ln(` re-parsed every
    /// argument nested in it, and parse time doubled per level (franken_manim
    /// fm-fmd-math-fuzz-budgets-k8fe: sixteen of them took 19 ms, a 564-byte
    /// fuzz input 0.48 s).
    unclosed_arguments: Vec<bool>,
    /// [`Self::matching_close`]'s answers, built on first use.
    close_table: std::cell::OnceCell<Vec<Option<usize>>>,
}

impl<'s> Parser<'s> {
    /// A parser over an already-lexed (and macro-expanded) token stream.
    fn with_tokens(src: &'s str, toks: Vec<Tok<'s>>) -> Self {
        let unclosed_arguments = vec![false; toks.len()];
        Self {
            src,
            toks,
            pos: 0,
            depth: 0,
            ligatures: true,
            physics: false,
            display_tags: false,
            display_tag: None,
            display_multline: None,
            restricted_text: false,
            argument_closes: Vec::new(),
            unclosed_arguments,
            close_table: std::cell::OnceCell::new(),
        }
    }

    #[inline(always)]
    fn peek(&self) -> Option<&Tok<'s>> {
        self.toks.get(self.pos)
    }

    #[inline(always)]
    fn next_tok(&mut self) -> Option<Tok<'s>> {
        let tok = self.toks.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    #[inline(always)]
    fn skip_spaces(&mut self) {
        while matches!(
            self.peek().map(|t| t.kind),
            Some(TokKind::Space | TokKind::Par)
        ) {
            self.pos += 1;
        }
    }

    /// Byte offset used for "at end of input" errors.
    #[inline(always)]
    fn here(&self) -> usize {
        self.peek().map_or(self.src.len(), |t| t.span.start)
    }

    fn descend<T>(
        &mut self,
        at: usize,
        f: impl FnOnce(&mut Self) -> Result<T, MathError>,
    ) -> Result<T, MathError> {
        if self.depth >= MAX_DEPTH {
            return Err(MathError::Budget {
                kind: BudgetKind::Nesting,
                limit: MAX_DEPTH,
                at,
            });
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    // ── Math mode ───────────────────────────────────────────────────────

    /// Parse a math-mode horizontal list until a stop token. Handles script
    /// clusters, `\limits` designators, and the infix `\over`-class split.
    #[allow(clippy::too_many_lines)]
    fn math_list(&mut self, stops: Stops) -> Result<(Vec<Node>, Reason), MathError> {
        let mut items: Vec<Node> = Vec::new();
        let mut over: Option<(usize, FracSpec, Span)> = None;
        // `(`s this list opened, for the `paren` stop.
        let mut parens = 0_usize;
        let reason = loop {
            let Some(tok) = self.peek().cloned() else {
                break Reason::EndOfInput;
            };
            match tok.kind {
                // Math mode ignores whitespace; a blank line there is a TeX
                // error the grammar tolerates, as it always has.
                TokKind::Space | TokKind::Par => {
                    self.pos += 1;
                }
                TokKind::EndGroup => {
                    self.pos += 1;
                    if stops.top {
                        items.push(Node::new(
                            NodeKind::Fragment(FragmentKind::UnmatchedClose),
                            tok.span,
                        ));
                        continue;
                    }
                    break Reason::EndGroup(tok.span);
                }
                TokKind::MathShift => {
                    self.pos += 1;
                    if stops.top {
                        items.push(Node::new(
                            NodeKind::Fragment(FragmentKind::RedundantMathShift),
                            tok.span,
                        ));
                        continue;
                    }
                    break Reason::MathShift(tok.span);
                }
                TokKind::AlignTab => {
                    self.pos += 1;
                    if stops.env {
                        break Reason::CellTab(tok.span);
                    }
                    items.push(Node::new(NodeKind::AlignTab, tok.span));
                }
                TokKind::Tie => {
                    self.pos += 1;
                    items.push(Node::new(NodeKind::Tie, tok.span));
                }
                TokKind::Sup | TokKind::Sub => {
                    self.script_cluster(&mut items)?;
                }
                TokKind::Char('\'') => {
                    self.script_cluster(&mut items)?;
                }
                TokKind::Char(']') if stops.bracket => {
                    self.pos += 1;
                    break Reason::BracketClose(tok.span);
                }
                TokKind::Char(')') if stops.paren && parens == 0 => {
                    self.pos += 1;
                    break Reason::ParenClose(tok.span);
                }
                TokKind::Char(c) => {
                    self.pos += 1;
                    if stops.paren {
                        match c {
                            '(' => parens += 1,
                            ')' => parens -= 1,
                            _ => {}
                        }
                    }
                    let mapped = map_math_char(c);
                    items.push(Node::new(
                        NodeKind::Symbol {
                            ch: mapped,
                            class: char_class(mapped),
                        },
                        tok.span,
                    ));
                }
                TokKind::BeginGroup => {
                    self.pos += 1;
                    let node = self.math_group_body(tok.span)?;
                    items.push(node);
                }
                TokKind::ControlSymbol('\\') => {
                    self.pos += 1;
                    if stops.env {
                        break Reason::CellBreak(tok.span);
                    }
                    items.push(Node::new(NodeKind::Linebreak, tok.span));
                }
                TokKind::ControlSymbol(c) => {
                    self.pos += 1;
                    match self.math_control_symbol(c, tok.span)? {
                        Some(node) => items.push(node),
                        None => break Reason::EndOfInput,
                    }
                }
                TokKind::ControlWord(name) => {
                    match self.math_control_word(name, tok.span, stops, &mut items, &mut over)? {
                        ControlFlow::Continue => {}
                        ControlFlow::Stop(reason) => break reason,
                    }
                }
            }
        };
        let items = resolve_over(items, over);
        Ok((items, reason))
    }

    /// A `{…}` group body in math mode. End of input closes the group
    /// (fragment semantics: the `}` lives in a later piece); the wrong
    /// closer stays a precise error.
    fn math_group_body(&mut self, open: Span) -> Result<Node, MathError> {
        let (items, reason) = self.descend(open.start, |p| p.math_list(Stops::default()))?;
        match reason {
            Reason::EndGroup(close) => Ok(Node::new(NodeKind::List(items), open.union(close))),
            Reason::EndOfInput => Ok(Node::new(
                NodeKind::List(items),
                Span::new(open.start, self.src.len()),
            )),
            other => Err(unexpected_close(&other, '{', open)),
        }
    }

    // Geometry-bearing arguments must be complete. Ordinary fragment
    // semantics would silently synthesize an empty target at end of input.
    fn required_group(&mut self, what: &str) -> Result<Node, MathError> {
        self.skip_spaces();
        let Some(Tok {
            kind: TokKind::BeginGroup,
            span,
            ..
        }) = self.peek().cloned()
        else {
            return Err(MathError::Malformed {
                what: format!("expected a braced {what}"),
                at: self.here(),
            });
        };
        self.pos += 1;
        let (items, reason) = self.descend(span.start, |p| p.math_list(Stops::default()))?;
        let Reason::EndGroup(close) = reason else {
            return Err(MathError::Malformed {
                what: format!("unclosed {what}"),
                at: span.start,
            });
        };
        Ok(Node::new(NodeKind::List(items), span.union(close)))
    }

    fn cancel_to(&mut self, span: Span) -> Result<Node, MathError> {
        let target = self.required_group("target of \\cancelto")?;
        let body = self.required_group("body of \\cancelto")?;
        for node in [&target, &body] {
            if matches!(&node.kind, NodeKind::List(items) if items.is_empty()) {
                return Err(MathError::Malformed {
                    what: "\\cancelto needs a target and a body".to_owned(),
                    at: node.span.start,
                });
            }
        }
        let whole = span.union(target.span).union(body.span);
        Ok(Node::new(
            NodeKind::CancelTo {
                target: Box::new(target),
                body: Box::new(body),
            },
            whole,
        ))
    }

    fn side_scripts(&mut self, what: &str) -> Result<Option<Box<Node>>, MathError> {
        let group = self.required_group(what)?;
        if let NodeKind::List(mut items) = group.kind {
            if items.is_empty() {
                return Ok(None);
            }
            if matches!(
                items.as_slice(),
                [Node {
                    kind: NodeKind::Scripts { base: None, .. },
                    ..
                }]
            ) {
                return Ok(items.pop().map(Box::new));
            }
        }
        Err(MathError::Malformed {
            what: format!("{what} must contain only subscript, superscript or prime marks"),
            at: group.span.start,
        })
    }

    fn side_set(&mut self, span: Span) -> Result<Node, MathError> {
        let left = self.side_scripts("left scripts of \\sideset")?;
        let right = self.side_scripts("right scripts of \\sideset")?;
        self.skip_spaces();
        let at = self.here();
        let mut operator = if matches!(self.peek().map(|t| t.kind), Some(TokKind::BeginGroup)) {
            self.required_group("operator of \\sideset")?
        } else {
            self.argument("operator of \\sideset")?
        };
        let whole = span.union(operator.span);
        if let NodeKind::List(items) = &mut operator.kind
            && items.len() == 1
        {
            operator = items.remove(0);
        }
        if !matches!(operator.kind, NodeKind::BigOp { .. }) {
            return Err(MathError::Malformed {
                what: "\\sideset requires a single large operator such as \\sum".to_owned(),
                at,
            });
        }
        Ok(Node::new(
            NodeKind::SideSet {
                left,
                right,
                operator: Box::new(operator),
            },
            whole,
        ))
    }

    /// amsmath's dots (amsmath.sty, `\mdots@` through `\dotsc`), which
    /// `\futurelet` the token after them:
    /// - `\dots` is `\cdots` before a binary operator or relation, `\dotsi`
    ///   before an integral, and otherwise low dots, with `\,` before a
    ///   closing delimiter or `$`;
    /// - `\dotso` and `\cdots` add `\,` before a comma, semicolon, period,
    ///   closing delimiter or `$`, and `\dotsc` the same except before a
    ///   comma;
    /// - `\dotsi` is `\!\cdots`.
    fn dots(&self, kind: Dots, span: Span, items: &mut Vec<Node>) {
        let next_index = (self.pos..self.toks.len())
            .find(|&i| !matches!(self.toks[i].kind, TokKind::Space | TokKind::Par));
        let next = match next_index {
            // A physics argument's closing delimiter is xparse's, and
            // `\argclose` comes after the argument instead.
            Some(index) if self.argument_closes.contains(&index) => DotsNext::Other,
            index => dots_next(index.map(|i| self.toks[i].kind)),
        };
        let before_stop = matches!(next, DotsNext::Stop | DotsNext::Close);
        let (centred, neg_thin, thin) = match kind {
            Dots::Auto => match next {
                DotsNext::BinRel => (true, false, false),
                DotsNext::Integral => (true, true, false),
                DotsNext::Close => (false, false, true),
                DotsNext::Comma | DotsNext::Stop | DotsNext::Other => (false, false, false),
            },
            Dots::Other => (false, false, before_stop || next == DotsNext::Comma),
            Dots::Centred => (true, false, before_stop || next == DotsNext::Comma),
            Dots::Comma => (false, false, before_stop),
            Dots::Integral => (true, true, false),
        };
        if neg_thin {
            items.push(Node::new(NodeKind::Space(SpaceKind::NegThin), span));
        }
        items.push(Node::new(
            NodeKind::Symbol {
                ch: if centred { '⋯' } else { '…' },
                class: crate::atom::AtomClass::Inner,
            },
            span,
        ));
        if thin {
            items.push(Node::new(NodeKind::Space(SpaceKind::Thin), span));
        }
    }

    /// The pifont escape (fm-j5t.4): a braced decimal code. The implemented
    /// codes live in `commands::ding_char`; anything else fails precisely,
    /// by full name.
    fn ding(&mut self, span: Span) -> Result<Node, MathError> {
        let (raw, raw_span) = self.raw_group("argument of \\ding")?;
        let span = span.union(raw_span);
        let Ok(code) = raw.parse::<u32>() else {
            return Err(MathError::Malformed {
                what: format!("the argument of \\ding must be a pifont number, got '{raw}'"),
                at: raw_span.start,
            });
        };
        let Some(ch) = commands::ding_char(code) else {
            return Err(MathError::UnsupportedCommand {
                name: format!("\\ding{{{code}}}"),
                span,
            });
        };
        Ok(Node::new(
            NodeKind::Symbol {
                ch,
                class: crate::atom::AtomClass::Ord,
            },
            span,
        ))
    }

    /// `\left<delim> … \right<delim>`, or with a fragment's null `\right`
    /// when the closing `\right` lives in a later piece.
    fn left_right(&mut self, span: Span) -> Result<Node, MathError> {
        let left = self.delimiter("\\left")?;
        let (body, reason) = self.descend(span.start, |p| {
            p.math_list(Stops {
                right: true,
                ..Stops::default()
            })
        })?;
        let right = match reason {
            Reason::Right(_) => self.delimiter("\\right")?,
            // A `\left` whose `\right` lives in a later piece: fragment-close
            // with the null delimiter.
            Reason::EndOfInput => Delim {
                ch: None,
                span: Span::new(self.src.len(), self.src.len()),
            },
            other => {
                return Err(MathError::Malformed {
                    what: format!(
                        "\\left at byte {} is closed by something other than \\right",
                        span.start
                    ),
                    at: other.span().start,
                });
            }
        };
        let span = span.union(right.span);
        Ok(Node::new(NodeKind::LeftRight { left, right, body }, span))
    }

    /// `\sqrt[index]{radicand}`.
    fn radical(&mut self, span: Span) -> Result<Node, MathError> {
        self.skip_spaces();
        let index = if matches!(self.peek().map(|t| t.kind), Some(TokKind::Char('['))) {
            let open = self.here();
            self.pos += 1;
            let (ix_items, reason) = self.descend(open, |p| {
                p.math_list(Stops {
                    bracket: true,
                    ..Stops::default()
                })
            })?;
            match reason {
                Reason::BracketClose(close) => Some(Box::new(Node::new(
                    NodeKind::List(ix_items),
                    Span::new(open, close.end),
                ))),
                Reason::EndOfInput => {
                    return Err(MathError::Malformed {
                        what: format!("unclosed '[' in \\sqrt index opened at byte {open}"),
                        at: self.src.len(),
                    });
                }
                other => {
                    return Err(MathError::Malformed {
                        what: format!(
                            "the \\sqrt index opened at byte {open} is not closed by ']'"
                        ),
                        at: other.span().start,
                    });
                }
            }
        } else {
            None
        };
        let radicand = self.argument("argument of \\sqrt")?;
        let span = span.union(radicand.span);
        Ok(Node::new(
            NodeKind::Radical {
                index,
                radicand: Box::new(radicand),
            },
            span,
        ))
    }

    /// amsmath's `\pod{\operator@font mod\mkern6mu#1}`, where `\pod` is
    /// `\if@display\mkern18mu\else\mkern8mu\fi(#1)`: the kern, the
    /// parenthesis, upright "mod" (ordinary letters, not an operator atom),
    /// 6 mu and the argument. Generated material carries the command's span,
    /// as macro bodies do.
    fn pmod(&mut self, span: Span) -> Result<Node, MathError> {
        let argument = self.argument("argument of \\pmod")?;
        let whole = span.union(argument.span);
        use crate::atom::AtomClass;
        let sym = |ch, class| Node::new(NodeKind::Symbol { ch, class }, span);
        let letters = "mod".chars().map(|ch| sym(ch, AtomClass::Ord)).collect();
        Ok(Node::new(
            NodeKind::List(vec![
                Node::new(
                    NodeKind::DisplayKern {
                        display_mu: 18,
                        text_mu: 8,
                    },
                    span,
                ),
                sym('(', AtomClass::Open),
                Node::new(
                    NodeKind::MathFont {
                        font: crate::node::MathFont::Roman,
                        body: Box::new(Node::new(NodeKind::List(letters), span)),
                    },
                    span,
                ),
                Node::new(NodeKind::Space(SpaceKind::Thin), span),
                Node::new(NodeKind::Space(SpaceKind::Thin), span),
                argument,
                sym(')', AtomClass::Close),
            ]),
            whole,
        ))
    }

    /// amsmath's `\if@display\mkern18mu\else\mkern12mu\fi{\operator@font
    /// mod}\,\,#1`: the kern, the upright word "mod" as one Ord (TeX's
    /// braces), 6 mu and the argument, with no class spacing around the word.
    fn modulus(&mut self, span: Span) -> Result<Node, MathError> {
        let argument = self.argument("argument of \\mod")?;
        let whole = span.union(argument.span);
        use crate::atom::AtomClass;
        let letters = "mod"
            .chars()
            .map(|ch| {
                Node::new(
                    NodeKind::Symbol {
                        ch,
                        class: AtomClass::Ord,
                    },
                    span,
                )
            })
            .collect();
        Ok(Node::new(
            NodeKind::List(vec![
                Node::new(
                    NodeKind::DisplayKern {
                        display_mu: 18,
                        text_mu: 12,
                    },
                    span,
                ),
                Node::new(
                    NodeKind::MathFont {
                        font: crate::node::MathFont::Roman,
                        body: Box::new(Node::new(NodeKind::List(letters), span)),
                    },
                    span,
                ),
                Node::new(NodeKind::Space(SpaceKind::Thin), span),
                Node::new(NodeKind::Space(SpaceKind::Thin), span),
                argument,
            ]),
            whole,
        ))
    }

    /// amsmath's `\xrightarrow` and `\xmapsto`: an optional bracketed
    /// below-label, then the mandatory braced above-label.
    fn xarrow(&mut self, name: &str, span: Span, mapsto: bool) -> Result<Node, MathError> {
        self.skip_spaces();
        let below = if matches!(self.peek().map(|t| t.kind), Some(TokKind::Char('['))) {
            let open = self.here();
            self.pos += 1;
            let (items, reason) = self.descend(open, |p| {
                p.math_list(Stops {
                    bracket: true,
                    ..Stops::default()
                })
            })?;
            match reason {
                Reason::BracketClose(close) => Some(Box::new(Node::new(
                    NodeKind::List(items),
                    Span::new(open, close.end),
                ))),
                Reason::EndOfInput => {
                    return Err(MathError::Malformed {
                        what: format!(
                            "unclosed '[' in the \\{name} below-label opened at byte {open}"
                        ),
                        at: self.src.len(),
                    });
                }
                other => {
                    return Err(MathError::Malformed {
                        what: format!(
                            "the \\{name} below-label opened at byte {open} is not \
                             closed by ']'"
                        ),
                        at: other.span().start,
                    });
                }
            }
        } else {
            None
        };
        let above = self.argument(&format!("argument of \\{name}"))?;
        let span = span.union(above.span);
        Ok(Node::new(
            NodeKind::XArrow {
                mapsto,
                above: Box::new(above),
                below,
            },
            span,
        ))
    }

    /// TeX's `\mathord` … `\mathinner`: the argument as one atom of `class`.
    fn classed(
        &mut self,
        name: &str,
        span: Span,
        class: crate::atom::AtomClass,
    ) -> Result<Node, MathError> {
        let body = self.argument(&format!("argument of \\{name}"))?;
        let span = span.union(body.span);
        Ok(Node::new(
            NodeKind::Classed {
                class,
                body: Box::new(body),
            },
            span,
        ))
    }

    /// A function physics redefines, in list position: the operator, then
    /// its physics arguments ([`Self::physics_arguments`]).
    fn physics_function(
        &mut self,
        name: &str,
        span: Span,
        cmd: Cmd,
        items: &mut Vec<Node>,
    ) -> Result<(), MathError> {
        let op = self.command_node(name, span, cmd)?;
        match physics_form(name) {
            Some(form) => self.physics_arguments(op, form, items),
            None => {
                items.push(op);
                Ok(())
            }
        }
    }

    /// physics.sty's argument forms for the functions it redefines under its
    /// default `trig` option, which the Reference's template loads:
    /// - `\trigbraces` (`m o d()`), the trig functions, `\log` and `\ln`:
    ///   `\cos[2](x)` is `\cos^{2}\argopen(x\argclose)`; a `[2]` with no
    ///   `(` after it stays as literal brackets;
    /// - `\opbraces` (`m g o d()`), `\exp`, `\det` and `\Pr`: the first of a
    ///   braced `{x}`, a bracketed `[x]` and a delimited `(x)` is `\fbraces`'s
    ///   braced argument between auto-sized braces, brackets or parentheses;
    ///   a later `[x]` or `(x)` stays literal.
    ///
    /// `\argopen(x\argclose)` is `\mathopen{}\mathclose{\left(x\right)}`: an
    /// empty Open atom, then a Close atom around the sized pair. xparse skips
    /// spaces before each argument and nests `(`/`)`. An argument with no
    /// closing delimiter in this list (a piece of a multi-part Tex) is not an
    /// argument, and the operator stays plain.
    fn physics_arguments(
        &mut self,
        op: Node,
        form: PhysicsForm,
        items: &mut Vec<Node>,
    ) -> Result<(), MathError> {
        let braced = match form {
            PhysicsForm::OpBraces => {
                self.skip_spaces();
                match self.peek().cloned() {
                    Some(Tok {
                        kind: TokKind::BeginGroup,
                        span,
                    }) => {
                        self.pos += 1;
                        Some(self.math_group_body(span)?)
                    }
                    _ => None,
                }
            }
            PhysicsForm::TrigBraces => None,
        };
        let bracketed = self.physics_delimited('[')?;
        let parenthesized = self.physics_delimited('(')?;
        use crate::atom::AtomClass;
        let literal =
            |items: &mut Vec<Node>, open: char, close: char, (body, span): (Vec<Node>, Span)| {
                items.push(Node::new(
                    NodeKind::Symbol {
                        ch: open,
                        class: AtomClass::Open,
                    },
                    Span::new(span.start, span.start + 1),
                ));
                items.extend(body);
                items.push(Node::new(
                    NodeKind::Symbol {
                        ch: close,
                        class: AtomClass::Close,
                    },
                    Span::new(span.end - 1, span.end),
                ));
            };
        // `\fbraces` passes its argument braced: one group in the pair.
        let grouped =
            |(body, span): (Vec<Node>, Span)| (vec![Node::new(NodeKind::List(body), span)], span);
        match form {
            PhysicsForm::TrigBraces => match (bracketed, parenthesized) {
                (power, Some(argument)) => {
                    let op = match power {
                        Some((power, span)) => {
                            let whole = op.span.union(span);
                            Node::new(
                                NodeKind::Scripts {
                                    base: Some(Box::new(op)),
                                    sub: None,
                                    sup: Some(Box::new(Node::new(NodeKind::List(power), span))),
                                    primes: Vec::new(),
                                },
                                whole,
                            )
                        }
                        None => op,
                    };
                    items.push(op);
                    push_argument(items, '(', ')', argument);
                }
                (Some(power), None) => {
                    items.push(op);
                    literal(items, '[', ']', power);
                }
                (None, None) => items.push(op),
            },
            PhysicsForm::OpBraces => {
                items.push(op);
                match (braced, bracketed, parenthesized) {
                    (Some(group), bracketed, parenthesized) => {
                        let span = group.span;
                        push_argument(items, '{', '}', (vec![group], span));
                        if let Some(bracketed) = bracketed {
                            literal(items, '[', ']', bracketed);
                        }
                        if let Some(parenthesized) = parenthesized {
                            literal(items, '(', ')', parenthesized);
                        }
                    }
                    (None, Some(bracketed), parenthesized) => {
                        push_argument(items, '[', ']', grouped(bracketed));
                        if let Some(parenthesized) = parenthesized {
                            literal(items, '(', ')', parenthesized);
                        }
                    }
                    (None, None, Some(parenthesized)) => {
                        push_argument(items, '(', ')', grouped(parenthesized));
                    }
                    (None, None, None) => {}
                }
            }
        }
        Ok(())
    }

    /// One of physics' bracket- or parenthesis-delimited arguments, after
    /// optional spaces: its list and the span from the opening delimiter
    /// through the closing one. `None`, with nothing consumed, when the next
    /// token is not `open` or the list ends before the closing delimiter.
    fn physics_delimited(&mut self, open: char) -> Result<Option<(Vec<Node>, Span)>, MathError> {
        let start = self.pos;
        self.skip_spaces();
        let Some(Tok {
            kind: TokKind::Char(c),
            span: open_span,
        }) = self.peek().cloned()
        else {
            self.pos = start;
            return Ok(None);
        };
        let open_index = self.pos;
        if c != open || self.unclosed_arguments[open_index] {
            self.pos = start;
            return Ok(None);
        }
        self.pos += 1;
        let close = self.matching_close();
        self.argument_closes.extend(close);
        let parsed = self.descend(open_span.start, |p| {
            p.math_list(Stops {
                bracket: open == '[',
                paren: open == '(',
                ..Stops::default()
            })
        });
        if close.is_some() {
            self.argument_closes.pop();
        }
        // The nesting budget is the input's refusal, not this argument's: a
        // retry one level shallower could fit, so falling back would make
        // the outcome depend on depth. Anything else, a refusal included, is
        // plain material that the ordinary list will parse (and refuse)
        // itself; that outcome depends only on the tokens from here on, so
        // it is remembered.
        match parsed {
            Ok((body, Reason::BracketClose(close) | Reason::ParenClose(close))) => {
                Ok(Some((body, open_span.union(close))))
            }
            Err(error @ MathError::Budget { .. }) => Err(error),
            Ok(_) | Err(_) => {
                self.unclosed_arguments[open_index] = true;
                self.pos = start;
                Ok(None)
            }
        }
    }

    /// The token index of the delimiter closing a physics argument whose
    /// opener was just consumed, counted as xparse counts: outside braces, a
    /// `(` nests a `(`-argument and the first `]` closes a `[`-argument.
    /// [`argument_close_table`] answers it for every opener in one pass, so
    /// a list of n openers costs O(n) rather than a scan to the end each.
    fn matching_close(&self) -> Option<usize> {
        let table = self
            .close_table
            .get_or_init(|| argument_close_table(&self.toks));
        table.get(self.pos.checked_sub(1)?).copied().flatten()
    }

    /// A control symbol in math mode. `Ok(None)` never occurs today; the
    /// option leaves room for stop-like symbols without reshaping callers.
    fn math_control_symbol(&mut self, c: char, span: Span) -> Result<Option<Node>, MathError> {
        let node = match c {
            ',' => Node::new(NodeKind::Space(SpaceKind::Thin), span),
            ':' => Node::new(NodeKind::Space(SpaceKind::Med), span),
            ';' => Node::new(NodeKind::Space(SpaceKind::Thick), span),
            '!' => Node::new(NodeKind::Space(SpaceKind::NegThin), span),
            ' ' => Node::new(NodeKind::Space(SpaceKind::ControlSpace), span),
            '{' => Node::new(
                NodeKind::Symbol {
                    ch: '{',
                    class: crate::atom::AtomClass::Open,
                },
                span,
            ),
            '}' => Node::new(
                NodeKind::Symbol {
                    ch: '}',
                    class: crate::atom::AtomClass::Close,
                },
                span,
            ),
            '|' => Node::new(
                NodeKind::Symbol {
                    ch: '‖',
                    class: crate::atom::AtomClass::Ord,
                },
                span,
            ),
            '%' | '$' | '&' | '#' | '_' => Node::new(
                NodeKind::Symbol {
                    ch: c,
                    class: crate::atom::AtomClass::Ord,
                },
                span,
            ),
            accent @ ('\'' | '"') => {
                return Err(MathError::Malformed {
                    what: format!(
                        "\\{accent} is a text-mode accent; inside mathematics \
                         use it within \\text{{…}}"
                    ),
                    at: span.start,
                });
            }
            other => {
                return Err(MathError::UnsupportedCommand {
                    name: format!("\\{other}"),
                    span,
                });
            }
        };
        Ok(Some(node))
    }

    /// A control word in math mode.
    #[allow(clippy::too_many_lines)]
    fn math_control_word(
        &mut self,
        name: &'s str,
        span: Span,
        stops: Stops,
        items: &mut Vec<Node>,
        over: &mut Option<(usize, FracSpec, Span)>,
    ) -> Result<ControlFlow, MathError> {
        if name == "tag" && self.display_tags {
            if !stops.top || self.depth != 0 {
                return Err(MathError::Malformed {
                    what: "\\tag is only supported at the top level of a standalone display"
                        .to_owned(),
                    at: span.start,
                });
            }
            self.pos += 1;
            self.read_display_tag(span)?;
            return Ok(ControlFlow::Continue);
        }
        let Some(cmd) = commands::lookup(name) else {
            return Err(MathError::UnsupportedCommand {
                name: format!("\\{name}"),
                span,
            });
        };
        self.pos += 1;
        match cmd {
            Cmd::UnsupportedT2 => {
                return Err(MathError::UnsupportedCommand {
                    name: format!("\\{name}"),
                    span,
                });
            }
            Cmd::OverInfix(spec) => {
                if over.is_some() {
                    return Err(MathError::Malformed {
                        what: format!(
                            "ambiguous mathematics: two \\over-class commands in one group \
                             (second is \\{name})"
                        ),
                        at: span.start,
                    });
                }
                *over = Some((items.len(), spec, span));
            }
            Cmd::Right => {
                if stops.right {
                    return Ok(ControlFlow::Stop(Reason::Right(span)));
                }
                if stops.top {
                    let delim = self.delimiter("\\right")?;
                    items.push(Node::new(
                        NodeKind::Fragment(FragmentKind::StrayRight(delim)),
                        span.union(delim.span),
                    ));
                    return Ok(ControlFlow::Continue);
                }
                return Err(MathError::Malformed {
                    what: "\\right without a matching \\left".to_owned(),
                    at: span.start,
                });
            }
            Cmd::End => {
                let (env_name, _) = self.raw_group("environment name after \\end")?;
                if stops.env {
                    return Ok(ControlFlow::Stop(Reason::EnvEnd {
                        name: env_name,
                        span,
                    }));
                }
                return Err(MathError::Malformed {
                    what: format!("\\end{{{env_name}}} without a matching \\begin"),
                    at: span.start,
                });
            }
            Cmd::Limits | Cmd::NoLimits => {
                let mode = if matches!(cmd, Cmd::Limits) {
                    Limits::Limits
                } else {
                    Limits::NoLimits
                };
                if !set_limits(items.last_mut(), mode) {
                    return Err(MathError::Malformed {
                        what: format!("\\{name} is only meaningful after a big operator"),
                        at: span.start,
                    });
                }
            }
            Cmd::StyleSwitch(style) => {
                items.push(Node::new(NodeKind::StyleChange(style), span));
            }
            Cmd::SizeChange(factor) => {
                items.push(Node::new(NodeKind::SizeChange(factor), span));
            }
            Cmd::AlignDecl(_) => {
                return Err(MathError::Malformed {
                    what: format!(
                        "\\{name} is a text-mode line-alignment declaration; \
                         it cannot appear inside mathematics"
                    ),
                    at: span.start,
                });
            }
            Cmd::LineSpacing(_) => {
                return Err(MathError::Malformed {
                    what: format!(
                        "\\{name} is a text-mode line-spacing declaration; \
                         it cannot appear inside mathematics"
                    ),
                    at: span.start,
                });
            }
            Cmd::Spacing(kind) => items.push(Node::new(NodeKind::Space(kind), span)),
            Cmd::Dots(kind) => self.dots(kind, span, items),
            // In its own function so this recursive frame does not grow (the
            // nesting bound's stack margin).
            cmd @ Cmd::OpName { .. } if self.physics && physics_form(name).is_some() => {
                self.physics_function(name, span, cmd, items)?;
            }
            other => {
                let node = self.command_node(name, span, other)?;
                items.push(node);
            }
        }
        Ok(ControlFlow::Continue)
    }

    /// A display label is a strict braced text argument, not an inline atom.
    /// Parsing it through the existing text grammar retains macro expansion,
    /// escaped characters, math islands and exact original-source spans.
    fn read_display_tag(&mut self, span: Span) -> Result<(), MathError> {
        if self.display_tag.is_some() {
            return Err(MathError::Malformed {
                what: "a standalone display can have only one \\tag".to_owned(),
                at: span.start,
            });
        }
        self.skip_spaces();
        let starred = matches!(self.peek().map(|tok| tok.kind), Some(TokKind::Char('*')));
        if starred {
            self.pos += 1;
            self.skip_spaces();
        }
        if !matches!(self.peek().map(|tok| tok.kind), Some(TokKind::BeginGroup)) {
            return Err(MathError::Malformed {
                what: "\\tag requires a braced text label".to_owned(),
                at: self.here(),
            });
        }
        let (mut body, argument_span) = self.text_island_argument("tag", false)?;
        if !starred {
            let paren = |ch: char| {
                Node::new(
                    NodeKind::TextRun {
                        text: ch.to_string(),
                        char_spans: vec![span],
                    },
                    span,
                )
            };
            body.insert(0, paren('('));
            body.push(paren(')'));
        }
        self.display_tag = Some(Node::new(NodeKind::List(body), span.union(argument_span)));
        Ok(())
    }

    /// Build the node for a self-contained (non-structural) command. Shared
    /// between list position and argument position.
    #[allow(clippy::too_many_lines)]
    fn command_node(&mut self, name: &str, span: Span, cmd: Cmd) -> Result<Node, MathError> {
        match cmd {
            Cmd::Sym { ch, class, .. } => Ok(Node::new(NodeKind::Symbol { ch, class }, span)),
            // In their own functions so this recursive frame does not grow.
            Cmd::Classed(class) => self.classed(name, span, class),
            // An argument's dots see no list after them.
            Cmd::Dots(kind) => Ok(plain_dots(kind, span)),
            Cmd::TextEllipsis => Ok(Node::new(NodeKind::TextEllipsis, span)),
            Cmd::AmsSym {
                ch,
                class,
                family,
                code,
            } => Ok(Node::new(
                NodeKind::AmsSymbol {
                    ch,
                    class,
                    family,
                    code,
                },
                span,
            )),
            Cmd::Hspace => self.hspace(name, span),
            Cmd::Logo(kind) => Ok(Node::new(NodeKind::Logo(kind), span)),
            Cmd::MathChoice => self.math_choice(name, span),
            Cmd::BigOp { ch, integral } => Ok(Node::new(
                NodeKind::BigOp {
                    ch,
                    limits: Limits::Default,
                    integral,
                },
                span,
            )),
            Cmd::OpName { rendered, limits } => Ok(Node::new(
                NodeKind::OpName {
                    name: rendered.to_owned(),
                    limits,
                },
                span,
            )),
            Cmd::OperatorName => self.operator_name(span),
            Cmd::Pmod => self.pmod(span),
            Cmd::Mod => self.modulus(span),
            Cmd::Accent(kind) => {
                let base = self.argument(&format!("argument of \\{name}"))?;
                let span = span.union(base.span);
                Ok(Node::new(
                    NodeKind::Accent {
                        accent: kind,
                        base: Box::new(base),
                    },
                    span,
                ))
            }
            Cmd::Frac(spec) => {
                let num = self.argument(&format!("numerator of \\{name}"))?;
                let den = self.argument(&format!("denominator of \\{name}"))?;
                let span = span.union(den.span);
                Ok(Node::new(
                    NodeKind::Frac {
                        num: Box::new(num),
                        den: Box::new(den),
                        spec,
                    },
                    span,
                ))
            }
            Cmd::Radical => self.radical(span),
            Cmd::Text => {
                let (body, body_span) = self.text_island_argument(name, true)?;
                Ok(Node::new(NodeKind::Text { body }, span.union(body_span)))
            }
            Cmd::TextStyled(style) => {
                let (body, body_span) = self.text_island_argument(name, true)?;
                Ok(Node::new(
                    NodeKind::TextStyled { style, body },
                    span.union(body_span),
                ))
            }
            Cmd::Alphabet(font) => {
                let body = self.argument(&format!("argument of \\{name}"))?;
                let span = span.union(body.span);
                Ok(Node::new(
                    NodeKind::MathFont {
                        font,
                        body: Box::new(body),
                    },
                    span,
                ))
            }
            Cmd::Phantom(kind) => {
                let body = self.argument(&format!("argument of \\{name}"))?;
                let span = span.union(body.span);
                Ok(Node::new(
                    NodeKind::Phantom {
                        kind,
                        body: Box::new(body),
                    },
                    span,
                ))
            }
            // These live in their own functions so this recursive frame does
            // not grow (the nesting bound's stack margin).
            Cmd::Boxed => self.boxed(name, span),
            Cmd::Cancel(kind) => self.cancel(name, kind, span),
            Cmd::DisplayTag => Err(MathError::Malformed {
                what: "\\tag requires the top level of a standalone display".to_owned(),
                at: span.start,
            }),
            Cmd::CancelTo => self.cancel_to(span),
            Cmd::SideSet => self.side_set(span),
            Cmd::Genfrac => self.genfrac(name, span),
            Cmd::CFrac => self.cfrac(name, span),
            Cmd::Stack(kind) => {
                let annotation = self.argument(&format!("first argument of \\{name}"))?;
                let base = self.argument(&format!("second argument of \\{name}"))?;
                let span = span.union(base.span);
                Ok(Node::new(
                    NodeKind::Stack {
                        kind,
                        annotation: Box::new(annotation),
                        base: Box::new(base),
                    },
                    span,
                ))
            }
            Cmd::XArrow { mapsto } => self.xarrow(name, span, mapsto),
            Cmd::Substack => self.substack(span),
            Cmd::Color => {
                let (color, span) = self.color_arguments(name, span)?;
                Ok(Node::new(NodeKind::ColorChange(color), span))
            }
            // xcolor's `\textcolor{c}{body}` is `{\color{c}body}`: a group
            // that opens with the declaration. TeX strips the argument's
            // braces, so a braced body's items join that group directly.
            Cmd::TextColor => {
                let (color, color_span) = self.color_arguments(name, span)?;
                let body = self.argument(&format!("argument of \\{name}"))?;
                let span = color_span.union(body.span);
                let mut items = vec![Node::new(NodeKind::ColorChange(color), color_span)];
                match body.kind {
                    NodeKind::List(body_items) => items.extend(body_items),
                    _ => items.push(body),
                }
                Ok(Node::new(NodeKind::List(items), span))
            }
            Cmd::Ding => self.ding(span),
            Cmd::SizedDelim { size, class } => {
                let delim = self.delimiter(&format!("\\{name}"))?;
                let span = span.union(delim.span);
                Ok(Node::new(
                    NodeKind::SizedDelim {
                        size,
                        class: class.unwrap_or(crate::atom::AtomClass::Ord),
                        delim,
                    },
                    span,
                ))
            }
            Cmd::Left => self.left_right(span),
            Cmd::Begin => self.environment(span, false),
            Cmd::UnsupportedT2 => Err(MathError::UnsupportedCommand {
                name: format!("\\{name}"),
                span,
            }),
            Cmd::OverInfix(_)
            | Cmd::Right
            | Cmd::End
            | Cmd::Limits
            | Cmd::NoLimits
            | Cmd::StyleSwitch(_)
            | Cmd::SizeChange(_)
            | Cmd::AlignDecl(_)
            | Cmd::LineSpacing(_)
            | Cmd::Spacing(_) => Err(MathError::Malformed {
                what: format!("\\{name} cannot be used in argument position"),
                at: span.start,
            }),
        }
    }

    /// One undelimited argument: a group, or a single token (with a
    /// command's own arguments, more lenient than TeX's single-token rule
    /// and harmless for corpus input, which is brace-disciplined).
    fn argument(&mut self, what: &str) -> Result<Node, MathError> {
        self.skip_spaces();
        let Some(tok) = self.peek().cloned() else {
            // End of input: the argument lives in a later piece of the
            // balanced whole (fragment semantics) — an empty list stands in.
            let end = self.src.len();
            let _ = what;
            return Ok(Node::new(NodeKind::List(Vec::new()), Span::new(end, end)));
        };
        match tok.kind {
            TokKind::BeginGroup => {
                self.pos += 1;
                self.math_group_body(tok.span)
            }
            TokKind::Char(c) => {
                self.pos += 1;
                let mapped = if c == '\'' { '′' } else { map_math_char(c) };
                Ok(Node::new(
                    NodeKind::Symbol {
                        ch: mapped,
                        class: char_class(mapped),
                    },
                    tok.span,
                ))
            }
            TokKind::ControlWord(name) => {
                let Some(cmd) = commands::lookup(name) else {
                    return Err(MathError::UnsupportedCommand {
                        name: format!("\\{name}"),
                        span: tok.span,
                    });
                };
                self.pos += 1;
                self.descend(tok.span.start, |p| p.command_node(name, tok.span, cmd))
            }
            TokKind::ControlSymbol(c) => {
                self.pos += 1;
                match self.math_control_symbol(c, tok.span)? {
                    Some(node) => Ok(node),
                    None => Err(MathError::Malformed {
                        what: format!("missing {what}"),
                        at: tok.span.start,
                    }),
                }
            }
            _ => Err(MathError::Malformed {
                what: format!("missing {what} (found an unusable token)"),
                at: tok.span.start,
            }),
        }
    }

    /// A text accent's base: the next character token, or a one-character
    /// braced group — TeX's accent argument rule.
    fn text_accent_argument(
        &mut self,
        accent: char,
        span: Span,
    ) -> Result<(char, Span), MathError> {
        match self.peek().cloned() {
            Some(tok) if matches!(tok.kind, TokKind::BeginGroup) => {
                let (raw, raw_span) = self.raw_group(&format!("argument of \\{accent}"))?;
                let mut chars = raw.chars();
                match (chars.next(), chars.next()) {
                    (Some(base), None) => Ok((base, raw_span)),
                    _ => Err(MathError::Malformed {
                        what: format!(
                            "the argument of \\{accent} must be one character, got {raw:?}"
                        ),
                        at: raw_span.start,
                    }),
                }
            }
            Some(tok) => {
                if let TokKind::Char(base) = tok.kind {
                    self.pos += 1;
                    Ok((base, tok.span))
                } else {
                    Err(MathError::Malformed {
                        what: format!("missing argument of \\{accent}"),
                        at: tok.span.start,
                    })
                }
            }
            None => Err(MathError::Malformed {
                what: format!("missing argument of \\{accent} at end of input"),
                at: span.end,
            }),
        }
    }

    /// The braced argument of `\text`-class commands: text mode. A single
    /// character is tolerated (`\text x`).
    fn text_island_argument(
        &mut self,
        name: &str,
        boxed: bool,
    ) -> Result<(Vec<Node>, Span), MathError> {
        self.skip_spaces();
        let Some(tok) = self.peek().cloned() else {
            return Err(MathError::Malformed {
                what: format!("missing argument of \\{name} at end of input"),
                at: self.src.len(),
            });
        };
        match tok.kind {
            TokKind::BeginGroup => {
                self.pos += 1;
                // `\text{…}` and its kin are boxes: horizontal mode from the
                // first token, so a leading space is glue (`n\text{ terms}`).
                let outer_restricted = self.restricted_text;
                self.restricted_text |= boxed;
                let parsed = self.descend(tok.span.start, |p| p.text_list(false, true, false));
                self.restricted_text = outer_restricted;
                let (items, reason) = parsed?;
                match reason {
                    Reason::EndGroup(close) => Ok((items, tok.span.union(close))),
                    Reason::EndOfInput => Err(MathError::Malformed {
                        what: format!("unclosed '{{' opened at byte {}", tok.span.start),
                        at: self.src.len(),
                    }),
                    other => Err(unexpected_close(&other, '{', tok.span)),
                }
            }
            TokKind::Char(c) => {
                self.pos += 1;
                let (text, char_spans) =
                    text_ligatures(&c.to_string(), &[tok.span], self.ligatures);
                Ok((
                    vec![Node::new(NodeKind::TextRun { text, char_spans }, tok.span)],
                    tok.span,
                ))
            }
            _ => Err(MathError::Malformed {
                what: format!("missing argument of \\{name}"),
                at: tok.span.start,
            }),
        }
    }

    /// A delimiter token after `\left`/`\right`/`\big`-class commands.
    fn delimiter(&mut self, after: &str) -> Result<Delim, MathError> {
        self.skip_spaces();
        let Some(tok) = self.peek().cloned() else {
            return Err(MathError::Malformed {
                what: format!("missing delimiter after {after} at end of input"),
                at: self.src.len(),
            });
        };
        match tok.kind {
            TokKind::Char('.') => {
                self.pos += 1;
                Ok(Delim {
                    ch: None,
                    span: tok.span,
                })
            }
            TokKind::Char(c) if commands::char_is_delim(c) => {
                self.pos += 1;
                let mapped = match c {
                    '<' => '⟨',
                    '>' => '⟩',
                    other => other,
                };
                Ok(Delim {
                    ch: Some(mapped),
                    span: tok.span,
                })
            }
            TokKind::ControlSymbol('|') => {
                self.pos += 1;
                Ok(Delim {
                    ch: Some('‖'),
                    span: tok.span,
                })
            }
            TokKind::ControlSymbol(c @ ('{' | '}')) => {
                self.pos += 1;
                Ok(Delim {
                    ch: Some(c),
                    span: tok.span,
                })
            }
            TokKind::ControlWord(name) => match commands::lookup(name) {
                Some(Cmd::Sym {
                    ch, delim: true, ..
                }) => {
                    self.pos += 1;
                    Ok(Delim {
                        ch: Some(ch),
                        span: tok.span,
                    })
                }
                Some(_) => Err(MathError::Malformed {
                    what: format!("\\{name} is not a delimiter (after {after})"),
                    at: tok.span.start,
                }),
                None => Err(MathError::UnsupportedCommand {
                    name: format!("\\{name}"),
                    span: tok.span,
                }),
            },
            _ => Err(MathError::Malformed {
                what: format!("expected a delimiter after {after}"),
                at: tok.span.start,
            }),
        }
    }

    /// A raw `{…}` group returned as source text (environment names, array
    /// column specs, `\color` arguments).
    /// `\color` / `\textcolor`'s optional `[model]` and braced colour, under
    /// xcolor's rules ([`crate::color::declaration`]). Returns the
    /// declaration and the span from the command through the closing brace.
    fn color_arguments(&mut self, name: &str, span: Span) -> Result<(ColorSpec, Span), MathError> {
        let model = self.raw_bracket(&format!("the colour model of \\{name}"))?;
        let (spec, spec_span) = self.raw_group(&format!("argument of \\{name}"))?;
        // Errors point at the colour itself, just inside its brace.
        let color = crate::color::declaration(
            &format!("\\{name}"),
            model.as_ref().map(|(model, _)| model.as_str()),
            &spec,
            spec_span.start + 1,
        )?;
        Ok((color, span.union(spec_span)))
    }

    /// An optional raw `[…]` argument without nesting (a colour model).
    fn raw_bracket(&mut self, what: &str) -> Result<Option<(String, Span)>, MathError> {
        self.skip_spaces();
        if !matches!(self.peek().map(|t| t.kind), Some(TokKind::Char('['))) {
            return Ok(None);
        }
        let open = self.here();
        self.pos += 1;
        loop {
            let Some(tok) = self.next_tok() else {
                return Err(MathError::Malformed {
                    what: format!("unclosed '[' in {what}, opened at byte {open}"),
                    at: self.src.len(),
                });
            };
            if matches!(tok.kind, TokKind::Char(']')) {
                let raw = self
                    .src
                    .get(open + 1..tok.span.start)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                return Ok(Some((raw, Span::new(open, tok.span.end))));
            }
        }
    }

    /// amsmath's `\genfrac{ldelim}{rdelim}{thickness}{style}{num}{den}`:
    /// TeX's `\abovewithdelims`, or `\atopwithdelims` for a 0 pt bar. An
    /// empty thickness is the font's default rule; the style is empty (the
    /// ambient one) or 0-3 (display, text, script, scriptscript).
    fn genfrac(&mut self, name: &str, span: Span) -> Result<Node, MathError> {
        let left = self.braced_delimiter(&format!("left delimiter of \\{name}"))?;
        let right = self.braced_delimiter(&format!("right delimiter of \\{name}"))?;
        let delims = match (left, right) {
            (None, None) => None,
            (Some(l), Some(r)) => Some((l, r)),
            (_, _) => {
                return Err(MathError::Malformed {
                    what: format!(
                        "\\{name} with a delimiter on one side only is not supported \
                         (franken_manim fm-tex-numbered-displays-bxl9)"
                    ),
                    at: span.start,
                });
            }
        };
        let (raw, raw_span) = self.raw_group(&format!("thickness of \\{name}"))?;
        let (bar, thickness) = if raw.is_empty() {
            (true, None)
        } else {
            let Some(length) = Length::parse(&raw) else {
                return Err(MathError::Malformed {
                    what: format!("\\{name}'s bar thickness `{raw}` is not a length"),
                    at: raw_span.start,
                });
            };
            (length.sp != 0, Some(length))
        };
        let (raw, raw_span) = self.raw_group(&format!("style of \\{name}"))?;
        let forced_style = match raw.as_str() {
            "" => None,
            "0" => Some(Style::Display),
            "1" => Some(Style::Text),
            "2" => Some(Style::Script),
            "3" => Some(Style::ScriptScript),
            _ => {
                return Err(MathError::Malformed {
                    what: format!("\\{name}'s style `{raw}` is not empty or 0-3"),
                    at: raw_span.start,
                });
            }
        };
        let num = self.argument(&format!("numerator of \\{name}"))?;
        let den = self.argument(&format!("denominator of \\{name}"))?;
        let span = span.union(den.span);
        Ok(Node::new(
            NodeKind::Frac {
                num: Box::new(num),
                den: Box::new(den),
                spec: FracSpec {
                    bar,
                    delims,
                    forced_style,
                    thickness: thickness.filter(|_| bar),
                    cfrac: None,
                },
            },
            span,
        ))
    }

    /// One braced delimiter argument: empty or `.` for none.
    fn braced_delimiter(&mut self, what: &str) -> Result<Option<char>, MathError> {
        self.skip_spaces();
        if !matches!(self.peek().map(|t| &t.kind), Some(TokKind::BeginGroup)) {
            return Err(MathError::Malformed {
                what: format!("missing {what} (expected '{{')"),
                at: self.here(),
            });
        }
        self.pos += 1;
        self.skip_spaces();
        let ch = if matches!(self.peek().map(|t| &t.kind), Some(TokKind::EndGroup)) {
            None
        } else {
            self.delimiter(what)?.ch
        };
        self.skip_spaces();
        match self.peek().map(|t| (&t.kind, t.span)) {
            Some((TokKind::EndGroup, _)) => {
                self.pos += 1;
                Ok(ch)
            }
            Some((_, at)) => Err(MathError::Malformed {
                what: format!("{what} must be a single delimiter"),
                at: at.start,
            }),
            None => Err(MathError::Malformed {
                what: format!("unclosed '{{' in {what}"),
                at: self.src.len(),
            }),
        }
    }

    /// TeX's `\mathchoice{D}{T}{S}{SS}`: four branches, one set.
    fn math_choice(&mut self, name: &str, span: Span) -> Result<Node, MathError> {
        let display = self.argument(&format!("display branch of \\{name}"))?;
        let text = self.argument(&format!("text branch of \\{name}"))?;
        let script = self.argument(&format!("script branch of \\{name}"))?;
        let scriptscript = self.argument(&format!("scriptscript branch of \\{name}"))?;
        let span = span.union(scriptscript.span);
        Ok(Node::new(
            NodeKind::MathChoice {
                branches: Box::new([display, text, script, scriptscript]),
            },
            span,
        ))
    }

    /// amsmath's `\boxed{…}`.
    fn boxed(&mut self, name: &str, span: Span) -> Result<Node, MathError> {
        let body = self.argument(&format!("argument of \\{name}"))?;
        let span = span.union(body.span);
        Ok(Node::new(
            NodeKind::Boxed {
                body: Box::new(body),
            },
            span,
        ))
    }

    /// The cancel package's `\cancel{…}` family in math mode.
    fn cancel(&mut self, name: &str, kind: CancelKind, span: Span) -> Result<Node, MathError> {
        let body = self.argument(&format!("argument of \\{name}"))?;
        let span = span.union(body.span);
        Ok(Node::new(
            NodeKind::Cancel {
                kind,
                body: Box::new(body),
            },
            span,
        ))
    }

    /// amsmath's `\cfrac[pos]{num}{den}`: a display-style `\frac` with the
    /// continued fraction's strut, numerator position and trailing kern.
    fn cfrac(&mut self, name: &str, span: Span) -> Result<Node, MathError> {
        let align = self.cfrac_position(name)?;
        let num = self.argument(&format!("numerator of \\{name}"))?;
        let den = self.argument(&format!("denominator of \\{name}"))?;
        let span = span.union(den.span);
        Ok(Node::new(
            NodeKind::Frac {
                num: Box::new(num),
                den: Box::new(den),
                spec: FracSpec {
                    forced_style: Some(Style::Display),
                    cfrac: Some(align),
                    ..FracSpec::PLAIN
                },
            },
            span,
        ))
    }

    /// `\cfrac`'s optional position: `[c]` (the default), `[l]` or `[r]`.
    fn cfrac_position(&mut self, name: &str) -> Result<LineAlign, MathError> {
        let Some((raw, raw_span)) = self.raw_bracket(&format!("position of \\{name}"))? else {
            return Ok(LineAlign::Center);
        };
        match raw.as_str() {
            "c" => Ok(LineAlign::Center),
            "l" => Ok(LineAlign::Left),
            "r" => Ok(LineAlign::Right),
            _ => Err(MathError::Malformed {
                what: format!("\\{name}'s position `{raw}` is not l, c or r"),
                at: raw_span.start,
            }),
        }
    }

    /// `\hspace{len}` and `\hspace*{len}`, in math and text mode alike. The
    /// star keeps the space at a line break; one-line layout has no breaks
    /// to discard it at, so both forms set the same glue.
    fn hspace(&mut self, name: &str, span: Span) -> Result<Node, MathError> {
        if matches!(self.peek().map(|tok| &tok.kind), Some(TokKind::Char('*'))) {
            self.pos += 1;
        }
        let (raw, raw_span) = self.raw_group(&format!("argument of \\{name}"))?;
        let Some(length) = Length::parse(&raw) else {
            return Err(MathError::Malformed {
                what: format!(
                    "\\{name}{{{raw}}} needs a fixed length such as 1cm, 6pt or 2em \
                     (rubber lengths such as \\fill, and mu, are not supported)"
                ),
                at: raw_span.start,
            });
        };
        Ok(Node::new(NodeKind::Skip(length), span.union(raw_span)))
    }

    /// `\operatorname{…}` and `\operatorname*{…}` (amsmath).
    ///
    /// Decodes TeX spacing and punctuation escapes (`\ `, `\,`, `\:`, `\;`,
    /// `~`, `\-`, `\_`, …) instead of leaving literal backslashes in the
    /// rendered operator name, and honors the starred form's display-limits
    /// placement.
    fn operator_name(&mut self, span: Span) -> Result<Node, MathError> {
        self.skip_spaces();
        let mut limits = false;
        if matches!(self.peek().map(|tok| &tok.kind), Some(TokKind::Char('*'))) {
            self.pos += 1;
            limits = true;
            self.skip_spaces();
        }
        let Some(open) = self.peek().cloned() else {
            return Err(MathError::Malformed {
                what: "missing argument of \\operatorname at end of input".to_owned(),
                at: self.src.len(),
            });
        };
        if !matches!(open.kind, TokKind::BeginGroup) {
            return Err(MathError::Malformed {
                what: "missing argument of \\operatorname (expected '{')".to_owned(),
                at: open.span.start,
            });
        }
        if self.depth >= MAX_DEPTH {
            return Err(MathError::Budget {
                kind: BudgetKind::Nesting,
                limit: MAX_DEPTH,
                at: open.span.start,
            });
        }
        self.pos += 1;
        let mut depth = 1_usize;
        let mut out = String::new();
        let mut pending_space = false;
        let mut suppress_space = false;
        let flush_space = |out: &mut String, pending: &mut bool| {
            if *pending && !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\u{2009}') {
                out.push(' ');
            }
            *pending = false;
        };
        loop {
            let Some(tok) = self.next_tok() else {
                return Err(MathError::Malformed {
                    what: format!(
                        "unclosed '{{' in argument of \\operatorname, opened at byte {}",
                        open.span.start
                    ),
                    at: self.src.len(),
                });
            };
            match tok.kind {
                TokKind::BeginGroup => {
                    depth += 1;
                    if self.depth.saturating_add(depth) > MAX_DEPTH {
                        return Err(MathError::Budget {
                            kind: BudgetKind::Nesting,
                            limit: MAX_DEPTH,
                            at: tok.span.start,
                        });
                    }
                }
                TokKind::EndGroup => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(Node::new(
                            NodeKind::OpName { name: out, limits },
                            span.union(tok.span),
                        ));
                    }
                }
                TokKind::Char(c) => {
                    flush_space(&mut out, &mut pending_space);
                    suppress_space = false;
                    out.push(c);
                }
                TokKind::Space | TokKind::Par => {
                    if !out.is_empty() && !suppress_space {
                        pending_space = true;
                    }
                }
                TokKind::Tie => {
                    pending_space = false;
                    suppress_space = false;
                    out.push(' ');
                }
                TokKind::Sub => {
                    flush_space(&mut out, &mut pending_space);
                    suppress_space = false;
                    out.push('_');
                }
                TokKind::Sup => {
                    flush_space(&mut out, &mut pending_space);
                    suppress_space = false;
                    out.push('^');
                }
                TokKind::AlignTab => {
                    flush_space(&mut out, &mut pending_space);
                    suppress_space = false;
                    out.push('&');
                }
                TokKind::MathShift => {
                    flush_space(&mut out, &mut pending_space);
                    suppress_space = false;
                    out.push('$');
                }
                TokKind::ControlSymbol(c) => match c {
                    ' ' | '\t' | '\n' | '\r' | ':' | ';' | '>' => {
                        pending_space = false;
                        suppress_space = false;
                        out.push(' ');
                    }
                    ',' => {
                        pending_space = false;
                        suppress_space = false;
                        out.push('\u{2009}');
                    }
                    '!' => {
                        pending_space = false;
                        suppress_space = true;
                    }
                    '-' | '_' | '%' | '&' | '$' | '#' | '{' | '}' => {
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push(c);
                    }
                    '\'' | '"' => {
                        let (base, base_span) = self.text_accent_argument(c, tok.span)?;
                        let Some(composed) = commands::compose_text_accent(c, base) else {
                            return Err(MathError::Malformed {
                                what: format!(
                                    "\\{c} has no composition over '{base}' \
                                     (the bundled faces carry the Latin-1 \
                                     acute and dieresis rows)"
                                ),
                                at: base_span.start,
                            });
                        };
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push(composed);
                    }
                    other => {
                        return Err(MathError::UnsupportedCommand {
                            name: format!("\\{other}"),
                            span: tok.span,
                        });
                    }
                },
                TokKind::ControlWord(w) => match w {
                    "thinspace" => {
                        pending_space = false;
                        suppress_space = false;
                        out.push('\u{2009}');
                    }
                    "medspace" | "thickspace" | "enspace" | "quad" | "qquad" | "space" => {
                        pending_space = false;
                        suppress_space = false;
                        out.push(' ');
                    }
                    "negthinspace" => {
                        pending_space = false;
                        suppress_space = true;
                    }
                    "textendash" => {
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push('–');
                    }
                    "textemdash" => {
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push('—');
                    }
                    "textunderscore" => {
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push('_');
                    }
                    "dots" | "ldots" | "hdots" => {
                        flush_space(&mut out, &mut pending_space);
                        suppress_space = false;
                        out.push_str("...");
                    }
                    // Transparent upright-text/roman wrappers: `\operatorname`
                    // is already set in the upright operator face, so inner
                    // `{…}` groups flatten naturally.
                    "text" | "textrm" | "mathrm" | "rm" | "operatorname" | "mbox" | "hbox" => {}
                    _ => match commands::lookup(w) {
                        Some(Cmd::Spacing(SpaceKind::Thin)) => {
                            pending_space = false;
                            suppress_space = false;
                            out.push('\u{2009}');
                        }
                        Some(Cmd::Spacing(SpaceKind::NegThin)) => {
                            pending_space = false;
                            suppress_space = true;
                        }
                        Some(Cmd::Spacing(_)) => {
                            pending_space = false;
                            suppress_space = false;
                            out.push(' ');
                        }
                        Some(Cmd::Sym { ch: '…', .. }) => {
                            flush_space(&mut out, &mut pending_space);
                            suppress_space = false;
                            out.push_str("...");
                        }
                        Some(Cmd::Sym { ch, .. }) => {
                            flush_space(&mut out, &mut pending_space);
                            suppress_space = false;
                            out.push(ch);
                        }
                        Some(Cmd::OpName { rendered, .. }) => {
                            flush_space(&mut out, &mut pending_space);
                            suppress_space = false;
                            out.push_str(rendered);
                        }
                        _ => {
                            return Err(MathError::UnsupportedCommand {
                                name: format!("\\{w}"),
                                span: tok.span,
                            });
                        }
                    },
                },
            }
        }
    }

    fn raw_group(&mut self, what: &str) -> Result<(String, Span), MathError> {
        self.skip_spaces();
        let Some(open) = self.peek().cloned() else {
            return Err(MathError::Malformed {
                what: format!("missing {what} at end of input"),
                at: self.src.len(),
            });
        };
        if !matches!(open.kind, TokKind::BeginGroup) {
            return Err(MathError::Malformed {
                what: format!("missing {what} (expected '{{')"),
                at: open.span.start,
            });
        }
        self.pos += 1;
        let mut depth = 1_usize;
        let content_start = open.span.end;
        loop {
            let Some(tok) = self.next_tok() else {
                return Err(MathError::Malformed {
                    what: format!(
                        "unclosed '{{' in {what}, opened at byte {}",
                        open.span.start
                    ),
                    at: self.src.len(),
                });
            };
            match tok.kind {
                TokKind::BeginGroup => depth += 1,
                TokKind::EndGroup => {
                    depth -= 1;
                    if depth == 0 {
                        let raw = self
                            .src
                            .get(content_start..tok.span.start)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        return Ok((raw, open.span.union(tok.span)));
                    }
                }
                _ => {}
            }
        }
    }

    /// `\begin{name}…\end{name}`. The line-alignment environments
    /// (`flushleft` / `center` / `flushright`) are text-mode constructs:
    /// they dispatch to [`Self::line_align_environment`] and are a precise
    /// error inside mathematics.
    fn environment(&mut self, begin_span: Span, text_mode: bool) -> Result<Node, MathError> {
        let (name, name_span) = self.raw_group("environment name after \\begin")?;
        if let Some(align) = commands::line_align_env(&name) {
            if !text_mode {
                return Err(MathError::Malformed {
                    what: format!(
                        "env:{name} is a text-mode line-alignment environment; \
                         it cannot appear inside mathematics"
                    ),
                    at: begin_span.start,
                });
            }
            return self.line_align_environment(&name, align, begin_span, name_span);
        }
        let def = if name == "multline*" && self.display_tags && !text_mode && self.depth == 0 {
            self.display_multline = Some(begin_span);
            Some(commands::EnvDef { has_spec: false })
        } else {
            commands::lookup_env(&name)
        };
        let Some(def) = def else {
            return Err(MathError::UnsupportedCommand {
                name: format!("env:{name}"),
                span: begin_span.union(name_span),
            });
        };
        let (spec, spec_at) = if def.has_spec {
            let argument = if matches!(name.as_str(), "alignedat" | "alignat*") {
                "alignment-pair count"
            } else {
                "column spec"
            };
            let (raw, span) = self.raw_group(&format!("{argument} of \\begin{{{name}}}"))?;
            (Some(raw), span.start)
        } else {
            (None, begin_span.start)
        };
        let max_columns = commands::alignment_columns(&name, spec.as_deref(), spec_at)?;
        let mut rows: Vec<Vec<Node>> = Vec::new();
        let mut row: Vec<Node> = Vec::new();
        let end_span = loop {
            let cell_fallback = self.here();
            let (cell_items, reason) = self.descend(begin_span.start, |p| {
                p.math_list(Stops {
                    env: true,
                    ..Stops::default()
                })
            })?;
            let cell_span = list_span(&cell_items, cell_fallback);
            row.push(Node::new(NodeKind::List(cell_items), cell_span));
            match reason {
                Reason::CellTab(tab) => {
                    if let Some(limit) = max_columns
                        && row.len() >= limit
                    {
                        return Err(MathError::Malformed {
                            what: format!("{name} permits at most {limit} cells per row"),
                            at: tab.start,
                        });
                    }
                    if name == "multline*" {
                        return Err(MathError::Malformed {
                            what: "'&' in multline* (each row is one complete equation line)"
                                .to_owned(),
                            at: tab.start,
                        });
                    }
                    if name == "substack" {
                        return Err(MathError::Malformed {
                            what: "'&' in the substack environment (it stacks a single \
                                   centered column)"
                                .to_owned(),
                            at: tab.start,
                        });
                    }
                }
                Reason::CellBreak(_) => {
                    rows.push(std::mem::take(&mut row));
                }
                Reason::EnvEnd {
                    name: end_name,
                    span,
                } => {
                    if end_name != name {
                        return Err(MathError::Malformed {
                            what: format!("\\begin{{{name}}} closed by \\end{{{end_name}}}"),
                            at: span.start,
                        });
                    }
                    rows.push(std::mem::take(&mut row));
                    break span;
                }
                Reason::EndOfInput => {
                    return Err(MathError::Malformed {
                        what: format!("unclosed \\begin{{{name}}}"),
                        at: self.src.len(),
                    });
                }
                other => {
                    return Err(MathError::Malformed {
                        what: format!("\\begin{{{name}}} interrupted before its \\end"),
                        at: other.span().start,
                    });
                }
            }
        };
        // LaTeX ignores the empty row a trailing \\ would create.
        if let Some(last) = rows.last()
            && last.len() == 1
            && matches!(&last[0].kind, NodeKind::List(items) if items.is_empty())
        {
            rows.pop();
        }
        // The end token's span is the \end control word; extend to cover the
        // trailing name group if the source has one.
        let full_end = self
            .toks
            .get(self.pos.saturating_sub(1))
            .map_or(end_span, |t| t.span);
        Ok(Node::new(
            NodeKind::Environment { name, spec, rows },
            begin_span.union(end_span).union(full_end),
        ))
    }

    /// A line-alignment environment (`flushleft` / `center` / `flushright`):
    /// the body is text-mode content split into lines at top-level `\\`,
    /// each line a [`NodeKind::List`]. As in the grid environments, LaTeX
    /// ignores the empty line a trailing `\\` would create; the `\begin`/
    /// `\end` tokens themselves produce no nodes (and no glyphs).
    fn line_align_environment(
        &mut self,
        name: &str,
        align: LineAlign,
        begin_span: Span,
        name_span: Span,
    ) -> Result<Node, MathError> {
        let mut lines: Vec<Node> = Vec::new();
        let end_span = loop {
            let line_fallback = self.here();
            let (items, reason) =
                self.descend(begin_span.start, |p| p.text_list(true, false, true))?;
            let line_span = list_span(&items, line_fallback);
            lines.push(Node::new(NodeKind::List(items), line_span));
            match reason {
                Reason::CellBreak(_) => {}
                Reason::EnvEnd {
                    name: end_name,
                    span,
                } => {
                    if end_name != name {
                        return Err(MathError::Malformed {
                            what: format!("\\begin{{{name}}} closed by \\end{{{end_name}}}"),
                            at: span.start,
                        });
                    }
                    break span;
                }
                Reason::EndOfInput => {
                    return Err(MathError::Malformed {
                        what: format!("unclosed \\begin{{{name}}}"),
                        at: self.src.len(),
                    });
                }
                other => {
                    return Err(MathError::Malformed {
                        what: format!("\\begin{{{name}}} interrupted before its \\end"),
                        at: other.span().start,
                    });
                }
            }
        };
        // LaTeX ignores the empty line a trailing \\ would create.
        if let Some(last) = lines.last()
            && matches!(&last.kind, NodeKind::List(items) if items.is_empty())
        {
            lines.pop();
        }
        let full_end = self
            .toks
            .get(self.pos.saturating_sub(1))
            .map_or(end_span, |t| t.span);
        Ok(Node::new(
            NodeKind::AlignBlock { align, lines },
            begin_span.union(name_span).union(end_span).union(full_end),
        ))
    }

    /// `\substack{line1 \\ line2 …}` — amsmath's multi-line subscript:
    /// the braced argument splits into rows on top-level `\\`, producing
    /// the same single-column centered grid the `substack` environment
    /// parses to (both forms share the node and the layout). A single
    /// unbraced token is a one-line stack, per TeX's argument rule; a
    /// `&` is a precise error (substack stacks one column). Fragment
    /// tolerance mirrors a group's own: end of input inside (or before)
    /// the argument closes the stack with what it has, because the
    /// closer can live in a later piece of the balanced whole.
    fn substack(&mut self, span: Span) -> Result<Node, MathError> {
        self.skip_spaces();
        let mut rows: Vec<Vec<Node>> = Vec::new();
        let mut arg_span = Span::new(span.end, span.end);
        match self.peek().map(|t| t.kind) {
            Some(TokKind::BeginGroup) => {
                let open = self.peek().map_or(span, |t| t.span);
                self.pos += 1;
                let mut row: Vec<Node> = Vec::new();
                let close = loop {
                    let cell_fallback = self.here();
                    let (items, reason) = self.descend(open.start, |p| {
                        p.math_list(Stops {
                            env: true,
                            ..Stops::default()
                        })
                    })?;
                    let cell_span = list_span(&items, cell_fallback);
                    row.push(Node::new(NodeKind::List(items), cell_span));
                    match reason {
                        Reason::CellBreak(_) => rows.push(std::mem::take(&mut row)),
                        Reason::CellTab(tab) => {
                            return Err(MathError::Malformed {
                                what: "'&' in \\substack (it stacks a single centered column)"
                                    .to_owned(),
                                at: tab.start,
                            });
                        }
                        Reason::EndGroup(close) => {
                            rows.push(std::mem::take(&mut row));
                            break close;
                        }
                        // The group's closer lives in a later piece:
                        // fragment-close with what the stack has.
                        Reason::EndOfInput => {
                            rows.push(std::mem::take(&mut row));
                            break Span::new(self.src.len(), self.src.len());
                        }
                        other => return Err(unexpected_close(&other, '{', open)),
                    }
                };
                arg_span = open.union(close);
                // LaTeX ignores the empty row a trailing \\ would create.
                if let Some(last) = rows.last()
                    && last.len() == 1
                    && matches!(&last[0].kind, NodeKind::List(items) if items.is_empty())
                {
                    rows.pop();
                }
            }
            // End of input: the argument lives in a later piece (fragment
            // semantics, as `argument` rules) — an empty stack stands in.
            None => {}
            // An unbraced single-token argument: a one-line stack.
            Some(_) => {
                let arg = self.argument("argument of \\substack")?;
                let at = arg.span;
                arg_span = at;
                rows.push(vec![Node::new(NodeKind::List(vec![arg]), at)]);
            }
        }
        Ok(Node::new(
            NodeKind::Environment {
                name: "substack".to_owned(),
                spec: None,
                rows,
            },
            span.union(arg_span),
        ))
    }

    /// A `^`/`_`/`'` script cluster attaching to the preceding atom (or to
    /// an empty base, as TeX does when a script opens a list). A
    /// `\mathchoice` is not an atom when TeX reads the script. Neither are
    /// `\cancel` and amsmath's over-arrows, which expand through mathpalette:
    /// scripts take an empty base after them. An explicit enclosing group
    /// remains a script-bearing atom.
    fn script_cluster(&mut self, items: &mut Vec<Node>) -> Result<(), MathError> {
        let base = match items.last() {
            Some(last)
                if intrinsic_class(last).is_some()
                    && !matches!(
                        last.kind,
                        NodeKind::MathChoice { .. }
                            | NodeKind::Cancel { .. }
                            | NodeKind::Accent {
                                accent: AccentKind::OverRightArrow | AccentKind::OverLeftArrow,
                                ..
                            }
                    ) =>
            {
                items.pop().map(Box::new)
            }
            _ => None,
        };
        let mut sup: Option<Box<Node>> = None;
        let mut sub: Option<Box<Node>> = None;
        let mut primes: Vec<Span> = Vec::new();
        let start_span = base.as_deref().map_or_else(
            || self.peek().map_or(Span::new(0, 0), |t| t.span),
            |b| b.span,
        );
        let mut end_span = start_span;
        loop {
            self.skip_spaces();
            let Some(tok) = self.peek().cloned() else {
                break;
            };
            match tok.kind {
                TokKind::Sup => {
                    if sup.is_some() || !primes.is_empty() {
                        return Err(MathError::Malformed {
                            what: "double superscript".to_owned(),
                            at: tok.span.start,
                        });
                    }
                    self.pos += 1;
                    let arg = self.descend(tok.span.start, |p| p.argument("superscript"))?;
                    end_span = end_span.union(arg.span);
                    sup = Some(Box::new(arg));
                }
                TokKind::Sub => {
                    if sub.is_some() {
                        return Err(MathError::Malformed {
                            what: "double subscript".to_owned(),
                            at: tok.span.start,
                        });
                    }
                    self.pos += 1;
                    let arg = self.descend(tok.span.start, |p| p.argument("subscript"))?;
                    end_span = end_span.union(arg.span);
                    sub = Some(Box::new(arg));
                }
                TokKind::Char('\'') => {
                    if sup.is_some() {
                        return Err(MathError::Malformed {
                            what: "double superscript (prime follows an explicit superscript)"
                                .to_owned(),
                            at: tok.span.start,
                        });
                    }
                    self.pos += 1;
                    primes.push(tok.span);
                    end_span = end_span.union(tok.span);
                }
                _ => break,
            }
        }
        items.push(Node::new(
            NodeKind::Scripts {
                base,
                sub,
                sup,
                primes,
            },
            start_span.union(end_span),
        ));
        Ok(())
    }

    // ── Text mode (the TexText contract) ────────────────────────────────

    /// Parse a text-mode list until a stop token. With `env` set the list
    /// is one line of a line-alignment environment: a top-level `\\` ends
    /// the line ([`Reason::CellBreak`]) and `\end{name}` ends the body
    /// ([`Reason::EnvEnd`]).
    #[allow(clippy::too_many_lines)]
    fn text_list(
        &mut self,
        env: bool,
        started: bool,
        paragraph: bool,
    ) -> Result<(Vec<Node>, Reason), MathError> {
        let mut items: Vec<Node> = Vec::new();
        let mut run = String::new();
        let mut run_spans: Vec<Span> = Vec::new();
        // The line break a paragraph end last made, which the end of the
        // list drops: a final \par sets no empty line.
        let mut par_break: Option<usize> = None;
        let reason = loop {
            let Some(tok) = self.peek().cloned() else {
                break Reason::EndOfInput;
            };
            match tok.kind {
                TokKind::Char(c) => {
                    self.pos += 1;
                    run.push(c);
                    run_spans.push(tok.span);
                }
                // TeX: a space is interword glue once the line has begun,
                // so `$x$ is` keeps the space after the island. Before
                // anything is set, a paragraph or line start drops it
                // (vertical mode), while a `\text{ …}` box (`started`)
                // keeps it.
                TokKind::Space => {
                    self.pos += 1;
                    if !run.is_empty() || line_begun(&items, started) {
                        run.push(' ');
                        run_spans.push(tok.span);
                    }
                }
                // A blank line or `\par` (`paragraph`: the mainland or an
                // alignment environment's line) ends the paragraph, as `\\`
                // ends a line under the Reference's `\centering`: its last
                // glue goes (\par's \unskip), and a line not begun, or
                // already ended, ends nothing. In a box or a group it stays an
                // interword space.
                TokKind::Par => {
                    self.pos += 1;
                    if !paragraph {
                        if !run.is_empty() || line_begun(&items, started) {
                            run.push(' ');
                            run_spans.push(tok.span);
                        }
                        continue;
                    }
                    unskip(&mut items, &mut run, &mut run_spans);
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    if line_begun(&items, false) {
                        if env {
                            break Reason::CellBreak(tok.span);
                        }
                        items.push(Node::new(NodeKind::Linebreak, tok.span));
                        par_break = Some(items.len() - 1);
                    }
                }
                TokKind::Tie => {
                    self.pos += 1;
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    items.push(Node::new(NodeKind::Tie, tok.span));
                }
                TokKind::MathShift => {
                    self.pos += 1;
                    // An immediately adjacent second '$' opens display
                    // mathematics ($$…$$).
                    // Canonical `\text{$$...$$}` is a display island. Restricted
                    // mode still refuses display environments below.
                    let display = matches!(self.peek().map(|t| t.kind), Some(TokKind::MathShift));
                    if display {
                        unskip(&mut items, &mut run, &mut run_spans);
                        self.pos += 1;
                    }
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    let (body, reason) =
                        self.descend(tok.span.start, |p| p.math_list(Stops::default()))?;
                    let close_end = match reason {
                        Reason::MathShift(close) => {
                            if display {
                                match self.peek().cloned() {
                                    Some(t) if matches!(t.kind, TokKind::MathShift) => {
                                        self.pos += 1;
                                        t.span.end
                                    }
                                    // Fragment: end of input stands in for
                                    // the second closing '$'.
                                    None => close.end,
                                    Some(t) => {
                                        return Err(MathError::Malformed {
                                            what: format!(
                                                "display mathematics opened with $$ at byte {} \
                                                 must close with $$",
                                                tok.span.start
                                            ),
                                            at: t.span.start,
                                        });
                                    }
                                }
                            } else {
                                close.end
                            }
                        }
                        // Fragment: the island's closer lives in a later
                        // piece; end of input closes it.
                        Reason::EndOfInput => self.src.len(),
                        other => {
                            return Err(MathError::Malformed {
                                what: format!(
                                    "the '$' math island opened at byte {} is interrupted",
                                    tok.span.start
                                ),
                                at: other.span().start,
                            });
                        }
                    };
                    items.push(Node::new(
                        NodeKind::MathIsland { body, display },
                        Span::new(tok.span.start, close_end),
                    ));
                }
                TokKind::BeginGroup => {
                    self.pos += 1;
                    // A group does not change mode: it begins mid-line
                    // exactly when its surroundings have.
                    let inner_started = !run.is_empty() || line_begun(&items, started);
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    let (body, reason) =
                        self.descend(tok.span.start, |p| p.text_list(false, inner_started, false))?;
                    match reason {
                        Reason::EndGroup(close) => {
                            items.push(Node::new(NodeKind::List(body), tok.span.union(close)));
                        }
                        Reason::EndOfInput => {
                            return Err(MathError::Malformed {
                                what: format!("unclosed '{{' opened at byte {}", tok.span.start),
                                at: self.src.len(),
                            });
                        }
                        other => return Err(unexpected_close(&other, '{', tok.span)),
                    }
                }
                TokKind::EndGroup => {
                    self.pos += 1;
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    break Reason::EndGroup(tok.span);
                }
                TokKind::AlignTab => {
                    return Err(MathError::Malformed {
                        what: "'&' outside an alignment".to_owned(),
                        at: tok.span.start,
                    });
                }
                TokKind::Sup | TokKind::Sub => {
                    // A bare script in prose ("e^0 = 1"): the Reference-era
                    // LaTeX recovers by inserting the missing '$'; keep the
                    // behavior as an explicit implicit island with an empty
                    // script base.
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    let mut cluster: Vec<Node> = Vec::new();
                    self.script_cluster(&mut cluster)?;
                    if let Some(node) = cluster.pop() {
                        let span = node.span;
                        items.push(Node::new(
                            NodeKind::MathIsland {
                                body: vec![node],
                                display: false,
                            },
                            span,
                        ));
                    }
                }
                TokKind::ControlSymbol(c) => {
                    self.pos += 1;
                    match c {
                        // Escapes join the surrounding run (per-char spans
                        // keep the two-byte provenance exact).
                        '$' | '%' | '&' | '#' | '_' | '{' | '}' => {
                            run.push(c);
                            run_spans.push(tok.span);
                            continue;
                        }
                        // The text accents (fm-j5t): `\'e`, `\"{o}` …
                        // compose to the precomposed glyph and join the
                        // surrounding word, span covering accent+base.
                        '\'' | '"' => {
                            let (base, base_span) = self.text_accent_argument(c, tok.span)?;
                            let Some(composed) = commands::compose_text_accent(c, base) else {
                                return Err(MathError::Malformed {
                                    what: format!(
                                        "\\{c} has no composition over '{base}' \
                                         (the bundled faces carry the Latin-1 \
                                         acute and dieresis rows)"
                                    ),
                                    at: base_span.start,
                                });
                            };
                            run.push(composed);
                            run_spans.push(tok.span.union(base_span));
                            continue;
                        }
                        _ => {}
                    }
                    // LaTeX's `\\` begins with `\unskip`: the glue before a
                    // line break (an interword space, a `\quad`) is not part
                    // of the line it ends, so a centered or flush-right line
                    // does not carry it as offset. In the alignment
                    // environments `\\` is \@centercr, whose \par drops one
                    // more glue.
                    if c == '\\' {
                        unskip(&mut items, &mut run, &mut run_spans);
                        if env {
                            unskip(&mut items, &mut run, &mut run_spans);
                        }
                    }
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    match c {
                        '\\' => {
                            if env {
                                break Reason::CellBreak(tok.span);
                            }
                            items.push(Node::new(NodeKind::Linebreak, tok.span));
                        }
                        ',' => items.push(Node::new(NodeKind::Space(SpaceKind::Thin), tok.span)),
                        ':' => items.push(Node::new(NodeKind::Space(SpaceKind::Med), tok.span)),
                        ';' => {
                            items.push(Node::new(NodeKind::Space(SpaceKind::Thick), tok.span));
                        }
                        '!' => {
                            items.push(Node::new(NodeKind::Space(SpaceKind::NegThin), tok.span));
                        }
                        ' ' => items.push(Node::new(
                            NodeKind::Space(SpaceKind::ControlSpace),
                            tok.span,
                        )),
                        other => {
                            return Err(MathError::UnsupportedCommand {
                                name: format!("\\{other}"),
                                span: tok.span,
                            });
                        }
                    }
                }
                TokKind::ControlWord("par") if paragraph => {
                    // `\par` is a blank line's paragraph end, spelled out.
                    self.toks[self.pos].kind = TokKind::Par;
                }
                TokKind::ControlWord(name) => {
                    if name == "dotso" {
                        self.text_other_dots(tok.span, &mut items, &mut run, &mut run_spans);
                        continue;
                    }
                    flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
                    if env && name == "end" {
                        self.pos += 1;
                        let (env_name, _) = self.raw_group("environment name after \\end")?;
                        break Reason::EnvEnd {
                            name: env_name,
                            span: tok.span,
                        };
                    }
                    let node = self.text_control_word(name, tok.span)?;
                    if node.is_text_display() {
                        unskip(&mut items, &mut run, &mut run_spans);
                    }
                    items.push(node);
                }
            }
        };
        flush_run(&mut items, &mut run, &mut run_spans, self.ligatures);
        if par_break.is_some_and(|index| index + 1 == items.len()) {
            items.pop();
        }
        Ok((items, reason))
    }

    /// A control word in text mode.
    fn text_control_word(&mut self, name: &'s str, span: Span) -> Result<Node, MathError> {
        let Some(cmd) = commands::lookup(name) else {
            return Err(MathError::UnsupportedCommand {
                name: format!("\\{name}"),
                span,
            });
        };
        self.pos += 1;
        match cmd {
            Cmd::TextEllipsis | Cmd::Dots(Dots::Auto) => {
                Ok(Node::new(NodeKind::TextEllipsis, span))
            }
            Cmd::Sym { ch: '…', .. } if name == "ldots" => {
                Ok(Node::new(NodeKind::TextEllipsis, span))
            }
            Cmd::UnsupportedT2 => Err(MathError::UnsupportedCommand {
                name: format!("\\{name}"),
                span,
            }),
            Cmd::TextStyled(style) => {
                let (body, body_span) = self.text_island_argument(name, false)?;
                Ok(Node::new(
                    NodeKind::TextStyled { style, body },
                    span.union(body_span),
                ))
            }
            // `\underline` in text mode is a styling island, not the math
            // accent.
            Cmd::Accent(AccentKind::UnderLine) => {
                let (body, body_span) = self.text_island_argument(name, true)?;
                Ok(Node::new(
                    NodeKind::TextStyled {
                        style: TextStyle::Underline,
                        body,
                    },
                    span.union(body_span),
                ))
            }
            Cmd::Text => {
                let (body, body_span) = self.text_island_argument(name, true)?;
                Ok(Node::new(NodeKind::List(body), span.union(body_span)))
            }
            // In text mode cancel.sty strikes `\hbox{…}`: a text body.
            Cmd::Cancel(kind) => {
                let (body, body_span) = self.text_island_argument(name, true)?;
                Ok(Node::new(
                    NodeKind::Cancel {
                        kind,
                        body: Box::new(Node::new(NodeKind::List(body), body_span)),
                    },
                    span.union(body_span),
                ))
            }
            Cmd::Spacing(kind) => Ok(Node::new(NodeKind::Space(kind), span)),
            Cmd::Hspace => self.hspace(name, span),
            Cmd::Logo(kind) => Ok(Node::new(NodeKind::Logo(kind), span)),
            // Size declarations are text-mode commands in LaTeX; they mark
            // the rest of the enclosing group, exactly as in math mode.
            Cmd::SizeChange(factor) => Ok(Node::new(NodeKind::SizeChange(factor), span)),
            // Line-alignment declarations (`\centering`): the marker the
            // layout engine reads when stacking `\\`-split lines.
            Cmd::AlignDecl(align) => Ok(Node::new(NodeKind::AlignChange(align), span)),
            // Line-spacing declarations (`\doublespacing`): the marker the
            // multi-line stacker reads.
            Cmd::LineSpacing(stretch) => Ok(Node::new(NodeKind::LineSpacing(stretch), span)),
            // `\color` is a text-mode declaration too, scoped like `\small`;
            // `\textcolor{c}{body}` is the group `{\color{c}body}`.
            Cmd::Color => {
                let (color, span) = self.color_arguments(name, span)?;
                Ok(Node::new(NodeKind::ColorChange(color), span))
            }
            Cmd::TextColor => {
                let (color, color_span) = self.color_arguments(name, span)?;
                let (body, body_span) = self.text_island_argument(name, false)?;
                let mut items = vec![Node::new(NodeKind::ColorChange(color), color_span)];
                items.extend(body);
                Ok(Node::new(
                    NodeKind::List(items),
                    color_span.union(body_span),
                ))
            }
            Cmd::Begin => {
                let node = self.environment(span, true)?;
                if self.restricted_text
                    && let NodeKind::Environment { name, .. } = &node.kind
                    && node.is_text_display()
                {
                    return Err(MathError::Malformed {
                        what: format!(
                            "env:{name} is a display environment; \
                             it cannot appear inside boxed text"
                        ),
                        at: span.start,
                    });
                }
                Ok(node)
            }
            Cmd::End => {
                let (env_name, _) = self.raw_group("environment name after \\end")?;
                Err(MathError::Malformed {
                    what: format!("\\end{{{env_name}}} without a matching \\begin"),
                    at: span.start,
                })
            }
            // A structural math command has no meaning in the text
            // mainland: precise error.
            Cmd::OverInfix(_) | Cmd::Right | Cmd::Limits | Cmd::NoLimits | Cmd::StyleSwitch(_) => {
                Err(MathError::Malformed {
                    what: format!("\\{name} is a math-mode command; wrap it in $…$"),
                    at: span.start,
                })
            }
            // A self-contained math command in the text mainland becomes an
            // implicit one-command math island. The Reference era's LaTeX
            // accepted `\dots`/`\Rightarrow`/`\pi` in TexText mainlands by
            // inserting the missing `$` and recovering; the corpus leans on
            // that, so the TexText contract keeps the behavior — explicitly
            // and losslessly, as a MathIsland node.
            other => {
                let body = self.descend(span.start, |p| p.command_node(name, span, other))?;
                let island_span = body.span.union(span);
                Ok(Node::new(
                    NodeKind::MathIsland {
                        body: vec![body],
                        display: false,
                    },
                    island_span,
                ))
            }
        }
    }

    /// amsmath's text `\dotso` is `\tdots@`, not `\textellipsis`:
    /// remove preceding glue, add a text space, and set low math dots
    /// with thin space. Punctuation gets another thin space; other
    /// successors get a text space, dropped at the paragraph end.
    fn text_other_dots(
        &mut self,
        span: Span,
        items: &mut Vec<Node>,
        run: &mut String,
        run_spans: &mut Vec<Span>,
    ) {
        self.pos += 1;
        let punctuation = matches!(
            self.peek().map(|t| t.kind),
            Some(TokKind::Char(',' | '.' | ';' | ':' | '?' | '!'))
        );
        let paragraph_end = matches!(
            self.peek().map(|t| t.kind),
            None | Some(TokKind::Par | TokKind::ControlWord("end" | "par"))
                | Some(TokKind::ControlSymbol('\\'))
        );
        unskip(items, run, run_spans);
        flush_run(items, run, run_spans, self.ligatures);
        items.push(Node::new(NodeKind::Space(SpaceKind::ControlSpace), span));
        let mut body = vec![
            plain_dots(Dots::Other, span),
            Node::new(NodeKind::Space(SpaceKind::Thin), span),
        ];
        if punctuation {
            body.push(Node::new(NodeKind::Space(SpaceKind::Thin), span));
        }
        items.push(Node::new(
            NodeKind::MathIsland {
                body,
                display: false,
            },
            span,
        ));
        if !punctuation && (self.restricted_text || !paragraph_end) {
            items.push(Node::new(NodeKind::Space(SpaceKind::ControlSpace), span));
        }
    }
}

/// Fold a recorded `\over`-class split into a single fraction node.
fn resolve_over(items: Vec<Node>, over: Option<(usize, FracSpec, Span)>) -> Vec<Node> {
    let Some((split, spec, over_span)) = over else {
        return items;
    };
    let mut num_items = items;
    let den_items = num_items.split_off(split.min(num_items.len()));
    let num_span = list_span(&num_items, over_span.start);
    let den_span = list_span(&den_items, over_span.end);
    let whole = num_span.union(den_span).union(over_span);
    vec![Node::new(
        NodeKind::Frac {
            num: Box::new(Node::new(NodeKind::List(num_items), num_span)),
            den: Box::new(Node::new(NodeKind::List(den_items), den_span)),
            spec,
        },
        whole,
    )]
}

/// Set the limits mode on the trailing big operator, reaching through an
/// already-attached script cluster. Returns false when there is no operator
/// to modify.
fn set_limits(last: Option<&mut Node>, mode: Limits) -> bool {
    match last.map(|n| &mut n.kind) {
        Some(NodeKind::BigOp { limits, .. }) => {
            *limits = mode;
            true
        }
        Some(NodeKind::OpName { limits, .. }) => {
            *limits = matches!(mode, Limits::Limits);
            true
        }
        Some(NodeKind::SideSet { operator, .. }) => set_limits(Some(operator), mode),
        Some(NodeKind::Scripts {
            base: Some(base), ..
        }) => set_limits(Some(base.as_mut()), mode),
        _ => false,
    }
}

/// What amsmath's dots read in the token after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DotsNext {
    /// `,`.
    Comma,
    /// `;` or `.`.
    Stop,
    /// A closing delimiter of amsmath's `\rightdelim@`, or `$`.
    Close,
    /// A binary operator or relation: `\keybin@`'s characters, a Bin or Rel
    /// symbol (`\not` among them), or a `\DOTSB` big operator.
    BinRel,
    /// A `\DOTSI` integral.
    Integral,
    /// Anything else, or the end of the list.
    Other,
}

/// A dots command without its look-ahead: low or centred dots as one Inner
/// atom.
fn plain_dots(kind: Dots, span: Span) -> Node {
    Node::new(
        NodeKind::Symbol {
            ch: if matches!(kind, Dots::Centred | Dots::Integral) {
                '⋯'
            } else {
                '…'
            },
            class: crate::atom::AtomClass::Inner,
        },
        span,
    )
}

/// Which of physics.sty's argument macros a redefined function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhysicsForm {
    /// `\trigbraces`: `m o d()`.
    TrigBraces,
    /// `\opbraces`: `m g o d()`.
    OpBraces,
}

/// The physics form of a function the grammar names, under the package's
/// default `trig` option.
fn physics_form(name: &str) -> Option<PhysicsForm> {
    match name {
        "sin" | "cos" | "tan" | "csc" | "sec" | "cot" | "arcsin" | "arccos" | "arctan" | "sinh"
        | "cosh" | "tanh" | "coth" | "log" | "ln" => Some(PhysicsForm::TrigBraces),
        "exp" | "det" | "Pr" => Some(PhysicsForm::OpBraces),
        _ => None,
    }
}

/// physics' `\argopen<open>body\argclose<close>`, which is
/// `\mathopen{}\mathclose{\left<open>body\right<close>}`: an empty Open
/// atom, then a Close atom around the sized pair. `span` runs from the
/// opening delimiter through the closing one.
fn push_argument(items: &mut Vec<Node>, open: char, close: char, (body, span): (Vec<Node>, Span)) {
    use crate::atom::AtomClass;
    let (left, right) = (
        Span::new(span.start, span.start + 1),
        Span::new(span.end - 1, span.end),
    );
    items.push(Node::new(
        NodeKind::Classed {
            class: AtomClass::Open,
            body: Box::new(Node::new(NodeKind::List(Vec::new()), left)),
        },
        left,
    ));
    let pair = Node::new(
        NodeKind::LeftRight {
            left: Delim {
                ch: Some(open),
                span: left,
            },
            right: Delim {
                ch: Some(close),
                span: right,
            },
            body,
        },
        span,
    );
    items.push(Node::new(
        NodeKind::Classed {
            class: AtomClass::Close,
            body: Box::new(pair),
        },
        span,
    ));
}

/// Classify the token after a dots command. Under pdfTeX amsmath reads a
/// character only through `\keybin@`, so other characters are `Other`.
fn dots_next(kind: Option<TokKind<'_>>) -> DotsNext {
    use crate::atom::AtomClass::{Bin, Rel};
    match kind {
        Some(TokKind::Char(',')) => DotsNext::Comma,
        Some(TokKind::Char(';' | '.')) => DotsNext::Stop,
        Some(TokKind::Char(')' | ']') | TokKind::ControlSymbol('}') | TokKind::MathShift) => {
            DotsNext::Close
        }
        Some(TokKind::Char('+' | '=' | '<' | '>' | '-' | '*' | ':')) => DotsNext::BinRel,
        Some(TokKind::ControlWord(
            "rbrack" | "rbrace" | "rangle" | "rceil" | "rfloor" | "rgroup" | "rmoustache" | "right"
            | "bigr" | "Bigr" | "biggr" | "Biggr",
        )) => DotsNext::Close,
        Some(TokKind::ControlWord(name)) => match commands::lookup(name) {
            Some(
                Cmd::Sym {
                    class: Bin | Rel, ..
                }
                | Cmd::AmsSym {
                    class: Bin | Rel, ..
                }
                | Cmd::BigOp {
                    integral: false, ..
                },
            ) => DotsNext::BinRel,
            Some(Cmd::BigOp { integral: true, .. }) => DotsNext::Integral,
            _ => DotsNext::Other,
        },
        _ => DotsNext::Other,
    }
}

/// Flush the pending text run into the item list.
/// Whether the current text line has begun, so a space is interword glue:
/// some node since the last `\\` sets material, or the list began mid-line
/// (`started`) and has not broken since. Declarations (`\small`,
/// `\color{…}`, `\centering` …) set nothing, so a space after one at a line
/// start is still dropped, as is a space after `\\`.
fn line_begun(items: &[Node], started: bool) -> bool {
    // The last material or break determines the state. A forward fold
    // rescans every preceding atom at each space after inline mathematics.
    for node in items.iter().rev() {
        if node.is_text_display() {
            return false;
        }
        match &node.kind {
            NodeKind::Linebreak => return false,
            // An ordinary group counts as material, even `{}`: the
            // corpus deliberately uses it to retain a leading space.
            // Only a group containing a display can end this text line.
            NodeKind::List(body) | NodeKind::TextStyled { body, .. }
                if body.iter().any(Node::contains_text_display) =>
            {
                // A display inside this group resets any incoming state,
                // so only the material following its last display matters.
                return line_begun(body, false);
            }
            NodeKind::StyleChange(_)
            | NodeKind::SizeChange(_)
            | NodeKind::ColorChange(_)
            | NodeKind::AlignChange(_)
            | NodeKind::LineSpacing(_) => {}
            _ => return true,
        }
    }
    started
}

/// TeX's `\unskip` at the end of a line: the last glue goes, whether a
/// trailing interword space of the pending run or the last finished run, or
/// an `\hskip` (`\quad`, `\hspace`, a control space). The text-mode `\,`
/// family are kerns, which it leaves.
fn unskip(items: &mut Vec<Node>, run: &mut String, run_spans: &mut Vec<Span>) {
    if run.ends_with(' ') {
        run.pop();
        run_spans.pop();
        return;
    }
    if !run.is_empty() {
        return;
    }
    match items.last_mut().map(|node| &mut node.kind) {
        Some(NodeKind::Space(kind)) if !kind.is_mu_glue() => {
            items.pop();
        }
        Some(NodeKind::Skip(_)) => {
            items.pop();
        }
        Some(NodeKind::TextRun { text, char_spans }) if text.ends_with(' ') => {
            text.pop();
            char_spans.pop();
        }
        _ => {}
    }
}

fn flush_run(items: &mut Vec<Node>, run: &mut String, run_spans: &mut Vec<Span>, ligatures: bool) {
    if run.is_empty() {
        run_spans.clear();
        return;
    }
    let (text, char_spans) =
        text_ligatures(&std::mem::take(run), &std::mem::take(run_spans), ligatures);
    let span = match (char_spans.first(), char_spans.last()) {
        (Some(first), Some(last)) => first.union(*last),
        _ => Span::new(0, 0),
    };
    items.push(Node::new(NodeKind::TextRun { text, char_spans }, span));
}

/// TeX's text-font characters for `` ` `` and `'`, the curly quotes
/// (franken_manim fm-5wq.56), and with `ligatures` the font's ligatures as
/// in cmr10's table: doubled quotes set as the double quotes, and `--` and
/// `---` as the en and em dashes. Without them (microtype's
/// `\DisableLigatures`, as in the Reference's template) `` `` `` is two
/// left quotes and `--` two hyphens (franken_manim fm-aia1). Math mode
/// never reaches this, so a math `'` stays a prime. Each produced
/// character spans the union of the source characters it replaced, which
/// keeps one span per character.
fn text_ligatures(run: &str, spans: &[Span], ligatures: bool) -> (String, Vec<Span>) {
    let chars: Vec<char> = run.chars().collect();
    let mut text = String::with_capacity(run.len());
    let mut out_spans = Vec::with_capacity(spans.len());
    let mut i = 0;
    while i < chars.len() {
        let next = |k: usize| chars.get(i + k).copied().filter(|_| ligatures);
        let (ch, width) = match (chars[i], next(1), next(2)) {
            ('-', Some('-'), Some('-')) => ('\u{2014}', 3),
            ('-', Some('-'), _) => ('\u{2013}', 2),
            ('`', Some('`'), _) => ('\u{201C}', 2),
            ('\'', Some('\''), _) => ('\u{201D}', 2),
            ('`', _, _) => ('\u{2018}', 1),
            ('\'', _, _) => ('\u{2019}', 1),
            (other, _, _) => (other, 1),
        };
        text.push(ch);
        let first = spans.get(i).copied().unwrap_or(Span::new(0, 0));
        let last = spans.get(i + width - 1).copied().unwrap_or(first);
        out_spans.push(first.union(last));
        i += width;
    }
    (text, out_spans)
}

/// For every `(` and `[` token, the index of the delimiter that would close a
/// physics argument opening there, as xparse counts: within one brace group,
/// `(` and `)` nest and the first `]` closes every `[` before it. A group's
/// end leaves its openers unclosed, as does the end of input.
fn argument_close_table(toks: &[Tok<'_>]) -> Vec<Option<usize>> {
    #[derive(Default)]
    struct Group {
        parens: Vec<usize>,
        brackets: Vec<usize>,
    }
    let mut table = vec![None; toks.len()];
    let mut groups = vec![Group::default()];
    for (index, tok) in toks.iter().enumerate() {
        match tok.kind {
            TokKind::BeginGroup => groups.push(Group::default()),
            TokKind::EndGroup => {
                groups.pop();
                if groups.is_empty() {
                    // An unmatched `}` ends the outermost list's openers too.
                    groups.push(Group::default());
                }
            }
            TokKind::Char(c) => {
                let Some(group) = groups.last_mut() else {
                    continue;
                };
                match c {
                    '(' => group.parens.push(index),
                    '[' => group.brackets.push(index),
                    ')' => {
                        if let Some(open) = group.parens.pop() {
                            table[open] = Some(index);
                        }
                    }
                    ']' => {
                        for open in group.brackets.drain(..) {
                            table[open] = Some(index);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    table
}

/// The current list was closed by the wrong closer.
fn unexpected_close(reason: &Reason, opener: char, open: Span) -> MathError {
    MathError::Malformed {
        what: format!(
            "the '{opener}' opened at byte {} is closed by the wrong construct",
            open.start
        ),
        at: reason.span().start,
    }
}

/// Control-flow outcome of a list-level control word.
enum ControlFlow {
    Continue,
    Stop(Reason),
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// The per-opener scan [`argument_close_table`] replaced (franken_manim
    /// fm-fmd-math-fuzz-budgets-k8fe), kept as the table's reference.
    fn close_by_scan(toks: &[Tok<'_>], after: usize, open: char) -> Option<usize> {
        let close = if open == '(' { ')' } else { ']' };
        let (mut braces, mut nested) = (0_usize, 0_usize);
        for (index, tok) in toks.iter().enumerate().skip(after) {
            match tok.kind {
                TokKind::BeginGroup => braces += 1,
                TokKind::EndGroup if braces == 0 => return None,
                TokKind::EndGroup => braces -= 1,
                TokKind::Char(c) if braces == 0 && c == close && nested == 0 => {
                    return Some(index);
                }
                TokKind::Char(c) if braces == 0 && c == close => nested -= 1,
                TokKind::Char('(') if braces == 0 && open == '(' => nested += 1,
                _ => {}
            }
        }
        None
    }

    #[test]
    fn the_close_table_agrees_with_the_scan() {
        let alphabet = ['(', ')', '[', ']', '{', '}', 'x', ' '];
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut openers = 0;
        for _ in 0..4_000 {
            let len = usize::try_from(next() % 40).unwrap();
            let source: String = (0..len)
                .map(|_| alphabet[usize::try_from(next() % 8).unwrap()])
                .collect();
            let toks = lex(&source);
            let table = argument_close_table(&toks);
            for (index, tok) in toks.iter().enumerate() {
                if let TokKind::Char(open @ ('(' | '[')) = tok.kind {
                    openers += 1;
                    assert_eq!(
                        table[index],
                        close_by_scan(&toks, index + 1, open),
                        "{source:?}, opener at token {index}"
                    );
                }
            }
        }
        assert!(openers > 10_000, "{openers} openers checked");
    }
}
