//! Lossless word-level refinement for prose in visual document comparisons.
//!
//! Whitespace runs are tokens too: reconstruction never inserts, normalizes or
//! drops a source character. Formatting and link attributes form part of token
//! identity. Code, mathematics, HTML, images and note references remain opaque.

use std::collections::BTreeMap;

use crate::ast::Inline;

use super::{DiffInline, DiffStats, RawDiffItem, count_inline_words, lcs_diff};

// Shared across both revisions of one inline block. Refusal falls back to the
// established whole-inline comparison; it never returns a partial refinement.
const MAX_TOKENS: usize = 65_536;
const MAX_SOURCE_NODES: usize = 131_072;
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONTEXTS: usize = 8_192;
const MAX_CONTEXT_DEPTH: usize = 128;
const MAX_OUTPUT_NODES: usize = 262_144;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

/// The exact enclosing semantics of a prose fragment. Borrowing attributes
/// avoids copying a long URL once per word during alignment.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Wrapper<'a> {
    Emphasis,
    Strong,
    Strikethrough,
    Link(&'a str, Option<&'a str>),
}

pub(super) fn children(inline: &Inline) -> Option<(Wrapper<'_>, &[Inline])> {
    match inline {
        Inline::Emphasis(children) => Some((Wrapper::Emphasis, children)),
        Inline::Strong(children) => Some((Wrapper::Strong, children)),
        Inline::Strikethrough(children) => Some((Wrapper::Strikethrough, children)),
        Inline::Link {
            dest,
            title,
            content,
        } => Some((Wrapper::Link(dest, title.as_deref()), content)),
        _ => None,
    }
}

impl Wrapper<'_> {
    fn text_bytes(self) -> usize {
        match self {
            Self::Link(dest, title) => dest.len().saturating_add(title.map_or(0, str::len)),
            _ => 0,
        }
    }

    fn wrap(self, children: Vec<Inline>) -> Inline {
        match self {
            Self::Emphasis => Inline::Emphasis(children),
            Self::Strong => Inline::Strong(children),
            Self::Strikethrough => Inline::Strikethrough(children),
            Self::Link(dest, title) => Inline::Link {
                dest: dest.to_owned(),
                title: title.map(str::to_owned),
                content: children,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Atom(&'a Inline),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Token<'a> {
    context: usize,
    piece: Piece<'a>,
}

struct Context<'a> {
    parent: usize,
    wrapper: Option<Wrapper<'a>>,
    depth: usize,
    text_bytes: usize,
}

struct Tokenizer<'a> {
    contexts: Vec<Context<'a>>,
    ids: BTreeMap<(usize, Wrapper<'a>), usize>,
    tokens_left: usize,
    nodes_left: usize,
    bytes_left: usize,
}

impl<'a> Tokenizer<'a> {
    fn new() -> Self {
        Self {
            contexts: vec![Context {
                parent: 0,
                wrapper: None,
                depth: 0,
                text_bytes: 0,
            }],
            ids: BTreeMap::new(),
            tokens_left: MAX_TOKENS,
            nodes_left: MAX_SOURCE_NODES,
            bytes_left: MAX_SOURCE_BYTES,
        }
    }

    fn context(&mut self, parent: usize, wrapper: Wrapper<'a>) -> Option<usize> {
        if let Some(&id) = self.ids.get(&(parent, wrapper)) {
            return Some(id);
        }
        let depth = self.contexts[parent].depth + 1;
        if depth > MAX_CONTEXT_DEPTH || self.contexts.len() >= MAX_CONTEXTS {
            return None;
        }
        let text_bytes = self.contexts[parent]
            .text_bytes
            .checked_add(wrapper.text_bytes())?;
        let id = self.contexts.len();
        self.contexts.push(Context {
            parent,
            wrapper: Some(wrapper),
            depth,
            text_bytes,
        });
        self.ids.insert((parent, wrapper), id);
        Some(id)
    }

    fn push(&mut self, out: &mut Vec<Token<'a>>, context: usize, piece: Piece<'a>) -> Option<()> {
        self.tokens_left = self.tokens_left.checked_sub(1)?;
        out.push(Token { context, piece });
        Some(())
    }

    fn text(&mut self, text: &'a str, context: usize, out: &mut Vec<Token<'a>>) -> Option<()> {
        let mut chars = text.char_indices();
        let (_, first) = chars.next()?;
        let mut whitespace = first.is_whitespace();
        let mut start = 0;
        for (index, ch) in chars {
            let next = ch.is_whitespace();
            if next != whitespace {
                self.push(out, context, Piece::Text(&text[start..index]))?;
                start = index;
                whitespace = next;
            }
        }
        self.push(out, context, Piece::Text(&text[start..]))
    }

    fn walk(
        &mut self,
        inlines: &'a [Inline],
        context: usize,
        out: &mut Vec<Token<'a>>,
        split_text: bool,
    ) -> Option<()> {
        for inline in inlines {
            self.nodes_left = self.nodes_left.checked_sub(1)?;
            self.bytes_left = self.bytes_left.checked_sub(node_bytes(inline))?;
            if let Inline::Text(text) = inline
                && !text.is_empty()
            {
                if split_text {
                    self.text(text, context, out)?;
                } else {
                    self.push(out, context, Piece::Text(text))?;
                }
            } else if let Some((wrapper, children)) = children(inline)
                && !children.is_empty()
            {
                let context = self.context(context, wrapper)?;
                self.walk(children, context, out, split_text)?;
            } else {
                // Empty wrappers/text remain present, and opaque leaves retain
                // their complete payload rather than entering prose tokenization.
                self.push(out, context, Piece::Atom(inline))?;
            }
        }
        Some(())
    }
}

/// Owned strings directly on a node; recursive children are charged separately.
fn node_bytes(inline: &Inline) -> usize {
    match inline {
        Inline::Text(text)
        | Inline::Code(text)
        | Inline::Html(text)
        | Inline::Math(text)
        | Inline::DisplayMath(text) => text.len(),
        Inline::Image { dest, title, alt } => dest
            .len()
            .saturating_add(title.as_ref().map_or(0, String::len))
            .saturating_add(alt.len()),
        Inline::Link { dest, title, .. } => dest
            .len()
            .saturating_add(title.as_ref().map_or(0, String::len)),
        Inline::FootnoteRef { id } => id.len(),
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Unchanged,
    Inserted,
    Deleted,
}

impl Kind {
    fn wrap(self, inline: Inline) -> DiffInline {
        match self {
            Self::Unchanged => DiffInline::Unchanged(inline),
            Self::Inserted => DiffInline::Inserted(inline),
            Self::Deleted => DiffInline::Deleted(inline),
        }
    }
}

struct Run {
    kind: Kind,
    context: usize,
    leaves: Vec<Inline>,
}

struct Output<'a, 'b> {
    contexts: &'b [Context<'a>],
    changes: Vec<DiffInline>,
    run: Option<Run>,
    nodes_left: usize,
    bytes_left: usize,
}

impl<'a, 'b> Output<'a, 'b> {
    fn new(contexts: &'b [Context<'a>]) -> Self {
        Self {
            contexts,
            changes: Vec::new(),
            run: None,
            nodes_left: MAX_OUTPUT_NODES,
            bytes_left: MAX_OUTPUT_BYTES,
        }
    }

    fn charge(&mut self, nodes: usize, bytes: usize) -> Option<()> {
        self.nodes_left = self.nodes_left.checked_sub(nodes)?;
        self.bytes_left = self.bytes_left.checked_sub(bytes)?;
        Some(())
    }

    fn push(&mut self, kind: Kind, token: Token<'a>) -> Option<()> {
        // Review markup must not cross a changed authored HTML tag. Keep the
        // complete-inline path for these edits, including enclosing links.
        if kind != Kind::Unchanged && matches!(token.piece, Piece::Atom(Inline::Html(_))) {
            return None;
        }
        if self
            .run
            .as_ref()
            .is_none_or(|run| run.kind != kind || run.context != token.context)
        {
            self.flush()?;
            self.run = Some(Run {
                kind,
                context: token.context,
                leaves: Vec::new(),
            });
        }
        match token.piece {
            Piece::Text(text) => {
                let extends_text = self
                    .run
                    .as_ref()
                    .and_then(|run| run.leaves.last())
                    .is_some_and(|leaf| matches!(leaf, Inline::Text(_)));
                self.charge(usize::from(!extends_text), text.len())?;
                let leaves = &mut self.run.as_mut()?.leaves;
                if let Some(Inline::Text(previous)) = leaves.last_mut() {
                    previous.push_str(text);
                } else {
                    leaves.push(Inline::Text(text.to_owned()));
                }
            }
            Piece::Atom(inline) => {
                self.charge(1, node_bytes(inline))?;
                self.run.as_mut()?.leaves.push(inline.clone());
            }
        }
        Some(())
    }

    fn flush(&mut self) -> Option<()> {
        let Some(run) = self.run.take() else {
            return Some(());
        };
        if run.context == 0 {
            self.changes
                .extend(run.leaves.into_iter().map(|leaf| run.kind.wrap(leaf)));
            return Some(());
        }
        let context = &self.contexts[run.context];
        self.charge(context.depth, context.text_bytes)?;
        let mut children = run.leaves;
        let mut current = run.context;
        while current != 0 {
            let context = &self.contexts[current];
            children = vec![context.wrapper?.wrap(children)];
            current = context.parent;
        }
        self.changes.push(run.kind.wrap(children.pop()?));
        Some(())
    }
}

fn whitespace(token: Token<'_>) -> bool {
    matches!(token.piece, Piece::Text(text) if text.chars().all(char::is_whitespace))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ContentKey<'a> {
    Text(&'a str),
    Code(&'a str),
    Math(&'a str),
    DisplayMath(&'a str),
    Html(&'a str),
    Image(&'a str, Option<&'a str>, &'a str),
    Footnote(&'a str),
    SoftBreak,
    HardBreak,
    Empty(Wrapper<'a>),
}

fn content_key<'a>(piece: Piece<'a>) -> Option<ContentKey<'a>> {
    Some(match piece {
        Piece::Text(text) => ContentKey::Text(text),
        Piece::Atom(Inline::Text(text)) => ContentKey::Text(text),
        Piece::Atom(Inline::Code(text)) => ContentKey::Code(text),
        Piece::Atom(Inline::Math(text)) => ContentKey::Math(text),
        Piece::Atom(Inline::DisplayMath(text)) => ContentKey::DisplayMath(text),
        Piece::Atom(Inline::Html(text)) => ContentKey::Html(text),
        Piece::Atom(Inline::Image { dest, title, alt }) => {
            ContentKey::Image(dest, title.as_deref(), alt)
        }
        Piece::Atom(Inline::FootnoteRef { id }) => ContentKey::Footnote(id),
        Piece::Atom(Inline::SoftBreak) => ContentKey::SoftBreak,
        Piece::Atom(Inline::HardBreak) => ContentKey::HardBreak,
        Piece::Atom(inline) => {
            let (wrapper, children) = children(inline)?;
            if !children.is_empty() {
                return None;
            }
            ContentKey::Empty(wrapper)
        }
    })
}

#[derive(Clone, Copy)]
struct Word<'a> {
    position: usize,
    token: Token<'a>,
    symbol: usize,
}

impl PartialEq for Word<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.symbol == other.symbol
    }
}

/// Intern exact borrowed payloads before the bounded quadratic/search phase.
/// Its comparisons are then constant-time even for many long, similar words.
fn words<'a>(
    tokens: &[Token<'a>],
    symbols: &mut BTreeMap<(usize, ContentKey<'a>), usize>,
) -> Option<Vec<Word<'a>>> {
    let mut out = Vec::new();
    for (position, &token) in tokens.iter().enumerate() {
        if whitespace(token) {
            continue;
        }
        let key = (token.context, content_key(token.piece)?);
        let next = symbols.len();
        let symbol = *symbols.entry(key).or_insert(next);
        out.push(Word {
            position,
            token,
            symbol,
        });
    }
    Some(out)
}

/// Whitespace belongs to the gap between matched words/objects. Retain equal
/// edges, then emit both exact unmatched middles. This is linear and cannot
/// let a row of spaces win alignment over matching authored words.
fn gap<'a>(output: &mut Output<'a, '_>, old: &[Token<'a>], new: &[Token<'a>]) -> Option<()> {
    let mut start = 0;
    while start < old.len()
        && start < new.len()
        && whitespace(old[start])
        && old[start] == new[start]
    {
        output.push(Kind::Unchanged, old[start])?;
        start += 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > start
        && new_end > start
        && whitespace(old[old_end - 1])
        && old[old_end - 1] == new[new_end - 1]
    {
        old_end -= 1;
        new_end -= 1;
    }
    for &token in &old[start..old_end] {
        output.push(Kind::Deleted, token)?;
    }
    for &token in &new[start..new_end] {
        output.push(Kind::Inserted, token)?;
    }
    for &token in &old[old_end..] {
        output.push(Kind::Unchanged, token)?;
    }
    Some(())
}

/// Refine prose while retaining the existing public change variants. The
/// caller owns exact original blocks; these fragments preserve each revision's
/// content and enclosing styles/attributes, with adjacent text coalesced.
pub(super) fn compare(
    old: &[Inline],
    new: &[Inline],
    stats: &mut DiffStats,
) -> Option<Vec<DiffInline>> {
    let mut tokenizer = Tokenizer::new();
    let mut old_tokens = Vec::new();
    let mut new_tokens = Vec::new();
    tokenizer.walk(old, 0, &mut old_tokens, true)?;
    tokenizer.walk(new, 0, &mut new_tokens, true)?;
    let mut symbols = BTreeMap::new();
    let old_words = words(&old_tokens, &mut symbols)?;
    let new_words = words(&new_tokens, &mut symbols)?;
    let mut output = Output::new(&tokenizer.contexts);
    let mut old_start = 0;
    let mut new_start = 0;
    let mut new_word = 0;
    for change in lcs_diff(&old_words, &new_words) {
        match change {
            RawDiffItem::Unchanged(old) => {
                let new = new_words.get(new_word)?;
                gap(
                    &mut output,
                    old_tokens.get(old_start..old.position)?,
                    new_tokens.get(new_start..new.position)?,
                )?;
                output.push(Kind::Unchanged, old.token)?;
                old_start = old.position + 1;
                new_start = new.position + 1;
                new_word += 1;
            }
            RawDiffItem::Inserted(_) => new_word += 1,
            RawDiffItem::Deleted(_) => {}
        }
    }
    gap(
        &mut output,
        &old_tokens[old_start..],
        &new_tokens[new_start..],
    )?;
    output.flush()?;
    // No partial statistics escape when token/output admission refuses.
    for change in &output.changes {
        match change {
            DiffInline::Inserted(inline) => count_inline_words(inline, &mut stats.words_inserted),
            DiffInline::Deleted(inline) => count_inline_words(inline, &mut stats.words_deleted),
            DiffInline::Unchanged(_) => {}
        }
    }
    Some(output.changes)
}

/// Decorations for the original tree, never a replacement AST. Text boundaries
/// are byte offsets in that exact leaf; opaque objects carry just one marker.
pub(super) enum Highlight {
    Text(Vec<(usize, bool)>),
    Atom(bool),
}

/// Recover the markers for one revision only after proving that its projected
/// fragments reproduce every original leaf and formatting/link context. This
/// keeps authored container boundaries intact, including adjacent equal links.
/// Publicly constructed inconsistent diffs retain the older rendering path.
pub(super) fn highlights(
    original: &[Inline],
    changes: &[DiffInline],
    after: bool,
) -> Option<Vec<Highlight>> {
    let mut tokenizer = Tokenizer::new();
    tokenizer.tokens_left = 2 * MAX_TOKENS;
    tokenizer.nodes_left = MAX_SOURCE_NODES + MAX_OUTPUT_NODES;
    tokenizer.bytes_left = MAX_SOURCE_BYTES + MAX_OUTPUT_BYTES;
    let mut leaves = Vec::new();
    tokenizer.walk(original, 0, &mut leaves, false)?;
    let mut fragments = Vec::new();
    let mut changed = Vec::new();
    for change in changes {
        let (inline, marked, include) = match change {
            DiffInline::Unchanged(inline) => (inline, false, true),
            DiffInline::Inserted(inline) => (inline, true, after),
            DiffInline::Deleted(inline) => (inline, true, !after),
        };
        let start = fragments.len();
        tokenizer.walk(std::slice::from_ref(inline), 0, &mut fragments, false)?;
        // Inspect both changed sides before selecting this revision. Otherwise
        // a whole-inline fallback could reenter decorated raw-HTML emission.
        if marked
            && fragments[start..]
                .iter()
                .any(|token| matches!(token.piece, Piece::Atom(Inline::Html(_))))
        {
            return None;
        }
        if include {
            changed.resize(fragments.len(), marked);
        } else {
            fragments.truncate(start);
        }
    }
    let mut index = 0;
    let mut offset = 0;
    let mut result = Vec::with_capacity(leaves.len());
    for leaf in leaves {
        match leaf.piece {
            Piece::Text(text) => {
                let mut consumed = 0;
                let mut spans: Vec<(usize, bool)> = Vec::new();
                while consumed < text.len() {
                    let fragment = fragments.get(index)?;
                    if fragment.context != leaf.context {
                        return None;
                    }
                    let Piece::Text(content) = fragment.piece else {
                        return None;
                    };
                    let remaining = content.get(offset..)?;
                    let length = remaining.len().min(text.len() - consumed);
                    if length == 0
                        || text.get(consumed..consumed + length)? != remaining.get(..length)?
                    {
                        return None;
                    }
                    consumed += length;
                    offset += length;
                    let marked = *changed.get(index)?;
                    if let Some((end, previous)) = spans.last_mut()
                        && *previous == marked
                    {
                        *end = consumed;
                    } else {
                        spans.push((consumed, marked));
                    }
                    if offset == content.len() {
                        index += 1;
                        offset = 0;
                    }
                }
                result.push(Highlight::Text(spans));
            }
            Piece::Atom(inline) => {
                let fragment = fragments.get(index)?;
                if offset != 0
                    || fragment.context != leaf.context
                    || fragment.piece != Piece::Atom(inline)
                {
                    return None;
                }
                result.push(Highlight::Atom(*changed.get(index)?));
                index += 1;
            }
        }
    }
    (index == fragments.len() && offset == 0).then_some(result)
}
