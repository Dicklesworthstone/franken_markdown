//! GitHub-style safe lowering of raw HTML into native Markdown nodes.
//!
//! READMEs routinely carry a little HTML: centered logo blocks, `<img>` with a
//! width, `<br>`, `<b>`/`<kbd>`, `<details>`/`<summary>`, comments that hold
//! lint directives. When raw HTML is not allowed through, fmd used to print
//! every such tag as literal text. This pass instead rewrites the HTML it
//! understands into ordinary AST nodes, the way GitHub's sanitizer keeps a
//! safe subset:
//!
//! - comments, processing instructions and declarations disappear,
//! - inline formatting tags become emphasis, strong, strikethrough or code,
//! - `<a href>` becomes a link and `<img src>` an image (both still pass the
//!   renderers' own safe-URL policies, so no new URL can become active),
//! - `<br>` is a hard break and `<hr>` a thematic break,
//! - block tags (`<p>`, `<div>`, `<h1>`..`<h6>`, `<pre>`, `<blockquote>`,
//!   `<ul>`/`<ol>`/`<li>`, `<table>`, `<details>`/`<summary>`) become
//!   paragraphs, headings, code blocks, quotes, lists and tables,
//! - presentational wrappers (`<span>`, `<sup>`, `<picture>`, ...) keep only
//!   their content, and attributes other than the few above are dropped.
//!
//! Any other tag (`<script>`, `<iframe>`, `<style>`, form controls, ...) stays
//! an [`Inline::Html`] node, which every renderer escapes into visible text,
//! exactly as before. The pass only ever *produces* native nodes, so it adds no
//! markup an escaping renderer would not already emit. It is pure, bounded by
//! the input size, and idempotent.

use std::borrow::Cow;

use crate::ast::{Align, Block, DefinitionItem, Document, Inline, List, ListItem, Table};

mod epub_tables;
mod table_spans;

/// Deepest nesting raw HTML may add (inline formatting frames, and block
/// containers such as quotes, lists and tables). Deeper tags keep their
/// content but add no level, so flat adversarial input like ten thousand
/// `<b>` tags cannot become an AST deep enough to exhaust a renderer's stack.
const MAX_HTML_NESTING: usize = 32;

/// Match the Markdown parser's bound on synthetic empty table cells. A small
/// raw HTML table can otherwise request a quadratic grid by combining one
/// wide row with many short rows. Only generated padding consumes this budget;
/// complete tables remain proportional to their original cell count.
const MAX_TABLE_PADDING_CELLS: usize = 512 * 1024;

/// Lower every raw HTML node in `doc` the pass understands. Documents without
/// raw HTML are returned borrowed.
///
/// A raw HTML table that would synthesize more than 512K empty cells keeps all
/// its source rows as paragraphs, with visible cell separators and a strong
/// first row. Inline content and row order are retained without expanding the
/// sparse grid. Tables within the limit keep their ordinary native structure.
/// Supported horizontal HTML spans retain merged-cell geometry and empty
/// covered slots. Tables with vertical spans keep the rectangular projection.
/// Overlapping or row-extending spans use the same text fallback.
#[must_use]
pub fn lower(doc: &Document) -> Cow<'_, Document> {
    if !blocks_have_html(&doc.blocks) {
        return Cow::Borrowed(doc);
    }
    Cow::Owned(Document {
        blocks: lower_blocks(&doc.blocks, &mut None, &mut None),
    })
}

/// Find a top-level publication title using the same supported HTML blocks and
/// inline contents as export. Skip containers such as quotes and lists, and
/// stop as soon as the caller accepts a heading. Ordinary Markdown headings
/// are borrowed without rebuilding the document.
pub(crate) fn first_heading_text(
    doc: &Document,
    mut title: impl FnMut(&[Inline]) -> Option<String>,
) -> Option<String> {
    for block in &doc.blocks {
        let candidate = match block {
            Block::Heading { inlines, .. } if inlines_have_html(inlines) => {
                title(&trim_inlines(lower_inlines(inlines)))
            }
            Block::Heading { inlines, .. } => title(inlines),
            Block::HtmlBlock(raw) if raw.contains("<h") || raw.contains("<H") => {
                lower_html_block(raw).iter().find_map(|block| match block {
                    Block::Heading { inlines, .. } => title(inlines),
                    _ => None,
                })
            }
            _ => None,
        };
        if candidate.is_some() {
            return candidate;
        }
    }
    None
}

/// The same lowering pass, with provenance for publication-owned heading IDs.
/// Each lowered heading records its original native-heading ordinal, in an
/// all-container source walk including note definitions. Headings introduced
/// by raw HTML have no source ordinal. The borrowed fast path needs no map.
/// This sidecar never changes the visible AST or parses an HTML node twice.
pub(crate) fn lower_with_heading_origins(
    doc: &Document,
) -> (Cow<'_, Document>, Option<Vec<Option<usize>>>) {
    if !blocks_have_html(&doc.blocks) {
        return (Cow::Borrowed(doc), None);
    }
    let mut origins = Some(HeadingOrigins::default());
    let lowered = Document {
        blocks: lower_blocks(&doc.blocks, &mut origins, &mut None),
    };
    (Cow::Owned(lowered), origins.map(|origins| origins.lowered))
}

/// EPUB readers retain real HTML table cells rather than the native grid
/// projection. Everything else follows the same lowering and heading-origin
/// walk, so navigation preflight and publication cannot disagree about IDs.
pub(crate) fn lower_for_epub(doc: &Document) -> (Cow<'_, Document>, Option<Vec<Option<usize>>>) {
    if !blocks_have_html(&doc.blocks) {
        return (Cow::Borrowed(doc), None);
    }
    let mut origins = Some(HeadingOrigins::default());
    let lowered = Document {
        blocks: lower_blocks_with_tables(&doc.blocks, &mut origins, &mut None, true),
    };
    (Cow::Owned(lowered), origins.map(|origins| origins.lowered))
}

/// A host-owned cumulative limit on synthesized empty HTML table cells.
/// Ordinary export keeps the existing per-table ceiling. Flow additionally
/// caps all grids in one preparation before any dense padding allocation.
pub(crate) struct LoweringBudget {
    remaining: usize,
    exhausted: bool,
}

impl LoweringBudget {
    pub(crate) const fn new(max_table_padding_cells: usize) -> Self {
        Self {
            remaining: max_table_padding_cells,
            exhausted: false,
        }
    }
}

type LoweredBlockGroup<'a> = (Cow<'a, [Block]>, Option<Vec<Option<usize>>>);

/// Lower one admitted source block group without losing its native heading
/// origins. The caller keeps its original enclosing span and audits the result.
/// A strict host budget refuses the whole preparation; it never silently
/// substitutes a different table solely to fit the host's resource limits.
pub(crate) fn lower_blocks_bounded<'a>(
    blocks: &'a [Block],
    budget: &mut LoweringBudget,
) -> Result<LoweredBlockGroup<'a>, ()> {
    if !blocks_have_html(blocks) {
        return Ok((Cow::Borrowed(blocks), None));
    }
    let mut origins = Some(HeadingOrigins::default());
    let lowered = lower_blocks(blocks, &mut origins, &mut Some(&mut *budget));
    if budget.exhausted {
        Err(())
    } else {
        Ok((Cow::Owned(lowered), origins.map(|origins| origins.lowered)))
    }
}

fn claim_table_padding(budget: Option<&mut LoweringBudget>, cells: usize) -> bool {
    let Some(budget) = budget else {
        return true;
    };
    if !budget.exhausted
        && let Some(remaining) = budget.remaining.checked_sub(cells)
    {
        budget.remaining = remaining;
        true
    } else {
        budget.exhausted = true;
        false
    }
}

#[derive(Default)]
struct HeadingOrigins {
    next_source: usize,
    lowered: Vec<Option<usize>>,
}

impl HeadingOrigins {
    fn inserted(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block {
                Block::Heading { .. } => self.lowered.push(None),
                Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                    self.inserted(inner);
                }
                Block::List(list) => {
                    for item in &list.items {
                        self.inserted(&item.blocks);
                    }
                }
                _ => {}
            }
        }
    }
}

fn blocks_have_html(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::HtmlBlock(_) => true,
        Block::Heading { inlines, .. } | Block::Paragraph(inlines) => inlines_have_html(inlines),
        Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
            blocks_have_html(inner)
        }
        Block::List(list) => list.items.iter().any(|item| blocks_have_html(&item.blocks)),
        Block::Table(table) => table
            .head
            .iter()
            .chain(table.rows.iter().flatten())
            .any(|cell| inlines_have_html(cell)),
        Block::DefinitionList(items) => items.iter().any(|item| {
            item.terms
                .iter()
                .chain(&item.definitions)
                .any(|inlines| inlines_have_html(inlines))
        }),
        Block::CodeBlock { .. } | Block::ThematicBreak | Block::MathBlock(_) | Block::PageBreak => {
            false
        }
    })
}

fn inlines_have_html(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Html(_) => true,
        Inline::Emphasis(children) | Inline::Strong(children) | Inline::Strikethrough(children) => {
            inlines_have_html(children)
        }
        Inline::Link { content, .. } => inlines_have_html(content),
        _ => false,
    })
}

fn lower_blocks(
    blocks: &[Block],
    origins: &mut Option<HeadingOrigins>,
    budget: &mut Option<&mut LoweringBudget>,
) -> Vec<Block> {
    lower_blocks_with_tables(blocks, origins, budget, false)
}

fn lower_blocks_with_tables(
    blocks: &[Block],
    origins: &mut Option<HeadingOrigins>,
    budget: &mut Option<&mut LoweringBudget>,
    preserve_tables: bool,
) -> Vec<Block> {
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            Block::HtmlBlock(html) => {
                let lowered = if preserve_tables {
                    epub_tables::lower(html)
                } else {
                    lower_html_block_with_budget(html, budget.as_deref_mut())
                };
                if let Some(origins) = origins {
                    origins.inserted(&lowered);
                }
                out.extend(lowered);
            }
            Block::Paragraph(inlines) => {
                let lowered = lower_inlines(inlines);
                if has_visible_content(&lowered) {
                    out.push(Block::Paragraph(trim_inlines(lowered)));
                }
            }
            Block::Heading { level, inlines } => {
                if let Some(origins) = origins {
                    origins.lowered.push(Some(origins.next_source));
                    origins.next_source += 1;
                }
                out.push(Block::Heading {
                    level: *level,
                    inlines: trim_inlines(lower_inlines(inlines)),
                });
            }
            Block::BlockQuote(inner) => out.push(Block::BlockQuote(lower_blocks_with_tables(
                inner,
                origins,
                budget,
                preserve_tables,
            ))),
            Block::FootnoteDefinition { id, blocks } => out.push(Block::FootnoteDefinition {
                id: id.clone(),
                blocks: lower_blocks_with_tables(blocks, origins, budget, preserve_tables),
            }),
            Block::List(list) => out.push(Block::List(List {
                ordered: list.ordered,
                start: list.start,
                tight: list.tight,
                items: list
                    .items
                    .iter()
                    .map(|item| ListItem {
                        task: item.task,
                        blocks: lower_blocks_with_tables(
                            &item.blocks,
                            origins,
                            budget,
                            preserve_tables,
                        ),
                    })
                    .collect(),
            })),
            Block::Table(table) => {
                // Admit before lowering: removing an empty HTML wrapper must
                // not reactivate invalid metadata that covered source content.
                let spans = table.spans().unwrap_or_default();
                out.push(Block::Table(Table {
                    col_spans: spans.columns.to_vec(),
                    row_spans: spans.rows.to_vec(),
                    align: table.align.clone(),
                    head: table.head.iter().map(|cell| lower_inlines(cell)).collect(),
                    rows: table
                        .rows
                        .iter()
                        .map(|row| row.iter().map(|cell| lower_inlines(cell)).collect())
                        .collect(),
                }));
            }
            Block::DefinitionList(items) => out.push(Block::DefinitionList(
                items
                    .iter()
                    .map(|item| DefinitionItem {
                        terms: item.terms.iter().map(|t| lower_inlines(t)).collect(),
                        definitions: item.definitions.iter().map(|d| lower_inlines(d)).collect(),
                    })
                    .collect(),
            )),
            other => out.push(other.clone()),
        }
        if budget.as_ref().is_some_and(|budget| budget.exhausted) {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// HTML tokenizing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    /// ASCII-lowercased element name.
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(String, String)>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Tag(Tag, &'a str),
    /// Comment, declaration, CDATA or processing instruction: dropped.
    Ignorable,
}

/// Split raw HTML into text runs, tags and ignorable markup. A `<` that does
/// not start well-formed markup is ordinary text.
fn pieces(html: &str) -> Vec<Piece<'_>> {
    let bytes = html.as_bytes();
    let mut scanner = MarkupScanner::new(html);
    let mut out = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some((piece, len)) = scanner.markup_at(i) else {
            i += 1;
            continue;
        };
        if text_start < i {
            out.push(Piece::Text(&html[text_start..i]));
        }
        out.push(piece);
        i += len;
        text_start = i;
    }
    if text_start < bytes.len() {
        out.push(Piece::Text(&html[text_start..]));
    }
    out
}

#[derive(Clone, Copy)]
enum MarkupEnd {
    Declaration,
    Comment,
    Cdata,
    Instruction,
}

impl MarkupEnd {
    fn token(self) -> &'static str {
        match self {
            Self::Declaration => ">",
            Self::Comment => "-->",
            Self::Cdata => "]]>",
            Self::Instruction => "?>",
        }
    }
}

/// Shared bounds for ignorable-markup searches. Each terminator is located
/// only when its first opener is encountered, so ordinary tags/text pay no
/// eager suffix scans. Missing or already-passed terminators reject subsequent
/// openers immediately. Successful forward searches consume their whole token.
/// Generic tag/attribute parsing retains its existing grammar and behavior.
struct MarkupScanner<'a> {
    html: &'a str,
    // Outer None: unsearched; Some(None): no such terminator in this fragment.
    last_ends: [Option<Option<usize>>; 4],
}

impl<'a> MarkupScanner<'a> {
    fn new(html: &'a str) -> Self {
        Self {
            html,
            last_ends: [None; 4],
        }
    }

    fn find_end(&mut self, kind: MarkupEnd, start: usize) -> Option<usize> {
        let token = kind.token();
        let last = match self.last_ends[kind as usize] {
            Some(last) => last,
            None => {
                #[cfg(test)]
                record_markup_search(self.html.len());
                let last = self.html.rfind(token);
                self.last_ends[kind as usize] = Some(last);
                last
            }
        };
        if !last.is_some_and(|end| end >= start) {
            return None;
        }
        let suffix = &self.html[start..];
        let relative = suffix.find(token);
        #[cfg(test)]
        record_markup_search(relative.map_or(suffix.len(), |end| end + token.len()));
        relative.map(|end| start + end)
    }

    fn markup_at(&mut self, start: usize) -> Option<(Piece<'a>, usize)> {
        let s = &self.html[start..];
        if let Some(rest) = s.strip_prefix("<!--") {
            // Short comments end before any following Markdown/resources.
            if rest.starts_with('>') {
                return Some((Piece::Ignorable, 5));
            }
            if rest.starts_with("->") {
                return Some((Piece::Ignorable, 6));
            }
            let end = self.find_end(MarkupEnd::Comment, start + 4)?;
            return Some((Piece::Ignorable, end + 3 - start));
        }
        if s.starts_with("<![CDATA[") {
            let end = self.find_end(MarkupEnd::Cdata, start + 9)?;
            return Some((Piece::Ignorable, end + 3 - start));
        }
        // Complete instructions own everything through '?>', even after an
        // earlier '>'. Incomplete ones keep the existing first-'>' fallback.
        if s.starts_with("<?")
            && let Some(end) = self.find_end(MarkupEnd::Instruction, start + 2)
        {
            return Some((Piece::Ignorable, end + 2 - start));
        }
        if s.starts_with("<!") || s.starts_with("<?") {
            let end = self.find_end(MarkupEnd::Declaration, start)?;
            return Some((Piece::Ignorable, end + 1 - start));
        }
        let (tag, len) = parse_tag(s)?;
        Some((Piece::Tag(tag, &s[..len]), len))
    }
}

#[cfg(test)]
std::thread_local! {
    // A deterministic upper bound: whole-fragment reverse searches plus the
    // prefix through each forward match (or the entire suffix on a miss).
    static MARKUP_SEARCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_markup_search(bytes: usize) {
    MARKUP_SEARCH_BYTES.with(|work| work.set(work.get().saturating_add(bytes)));
}

fn parse_tag(s: &str) -> Option<(Tag, usize)> {
    parse_tag_with_destination(s).map(|(tag, len, _)| (tag, len))
}

/// Retain the first supported URL attribute's original value range for rebasing.
/// The range includes its quotes (if any), so an unquoted source can safely
/// become a quoted URL without changing any neighboring source bytes.
fn parse_tag_with_destination(s: &str) -> Option<(Tag, usize, Option<std::ops::Range<usize>>)> {
    let bytes = s.as_bytes();
    let mut i = 1usize;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    if !bytes.get(i)?.is_ascii_alphabetic() {
        return None;
    }
    while bytes
        .get(i)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-')
    {
        i += 1;
    }
    let name = s[name_start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    let destination_name = match name.as_str() {
        "a" => "href",
        "img" => "src",
        _ => "",
    };
    let mut destination = None;
    let mut saw_destination = false;
    loop {
        let before_space = i;
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        match bytes.get(i)? {
            b'>' => {
                return Some((tag(name, closing, self_closing, attrs), i + 1, destination));
            }
            b'/' if bytes.get(i + 1) == Some(&b'>') && !closing => {
                self_closing = true;
                return Some((tag(name, closing, self_closing, attrs), i + 2, destination));
            }
            _ if closing => return None,
            // Attributes must be separated from the name and each other.
            _ if i == before_space => return None,
            _ => {}
        }
        let attr_start = i;
        if !bytes
            .get(i)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_' || *b == b':')
        {
            return None;
        }
        while bytes
            .get(i)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
        {
            i += 1;
        }
        let attr_name = s[attr_start..i].to_ascii_lowercase();
        let mut j = i;
        while bytes.get(j).is_some_and(u8::is_ascii_whitespace) {
            j += 1;
        }
        let mut value = String::new();
        if bytes.get(j) == Some(&b'=') {
            j += 1;
            while bytes.get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            let value_start = j;
            match *bytes.get(j)? {
                quote @ (b'"' | b'\'') => {
                    let close = s[j + 1..].find(char::from(quote))?;
                    value = decode_entities(&s[j + 1..j + 1 + close]);
                    j += close + 2;
                }
                _ => {
                    let start = j;
                    while bytes.get(j).is_some_and(|b| {
                        !b.is_ascii_whitespace()
                            && !matches!(b, b'"' | b'\'' | b'=' | b'<' | b'>' | b'`')
                    }) {
                        j += 1;
                    }
                    if start == j {
                        return None;
                    }
                    value = decode_entities(&s[start..j]);
                }
            }
            if attr_name == destination_name && !saw_destination {
                destination = Some(value_start..j);
            }
            i = j;
        }
        saw_destination |= attr_name == destination_name;
        attrs.push((attr_name, value));
    }
}

/// One supported HTML URL, with its complete original attribute-value token.
/// The first attribute wins, matching both safe lowering and HTML sanitizing.
pub(crate) struct UrlSpan {
    pub range: std::ops::Range<usize>,
    pub destination: String,
    pub kind: UrlKind,
}

impl UrlSpan {
    /// A quoted URL's meaningful source bytes, excluding its original quotes
    /// and surrounding literal whitespace. This lets native source edits keep
    /// line breaks and container prefixes that a Markdown HTML node omits.
    pub(crate) fn quoted_content_range(&self, html: &str) -> Option<std::ops::Range<usize>> {
        let raw = html.get(self.range.clone())?;
        let quote = *raw.as_bytes().first()?;
        if !matches!(quote, b'\'' | b'"') || raw.as_bytes().last() != Some(&quote) {
            return None;
        }
        let inner = raw.get(1..raw.len().checked_sub(1)?)?;
        let trimmed = inner.trim();
        if trimmed.is_empty() {
            return None;
        }
        let start = self.range.start + 1 + inner.len() - inner.trim_start().len();
        Some(start..start + trimmed.len())
    }
}

pub(crate) fn url_spans(html: &str) -> impl Iterator<Item = UrlSpan> + '_ {
    let mut cursor = 0;
    let mut scanner = MarkupScanner::new(html);
    std::iter::from_fn(move || {
        while let Some(relative) = html[cursor..].find('<') {
            let start = cursor + relative;
            let Some((piece, len)) = scanner.markup_at(start) else {
                cursor = start + 1;
                continue;
            };
            cursor = start + len;
            let Piece::Tag(tag, original) = piece else {
                continue;
            };
            let (attribute, kind) = match tag.name.as_str() {
                "a" if !tag.closing => ("href", UrlKind::Link),
                "img" if !tag.closing => ("src", UrlKind::Image),
                _ => continue,
            };
            if let Some(destination) = tag.attr(attribute).map(str::trim).filter(|s| !s.is_empty())
                && let Some((_, _, Some(range))) = parse_tag_with_destination(original)
            {
                return Some(UrlSpan {
                    range: start + range.start..start + range.end,
                    destination: destination.to_owned(),
                    kind,
                });
            }
        }
        None
    })
}

/// Image occurrences in actual raw markup. Reuse the renderer's tokenizer and
/// image attributes so comments/declarations, escaped tags and tag-looking text
/// inside quoted attributes cannot invent assets. This is deliberately the
/// union needed by publication: allowed raw HTML can retain img elements inside
/// code/pre even when safe lowering would flatten them into native code text.
/// The iterator parses one token at a time, allowing callers to enforce their
/// own occurrence limit before retaining another image.
pub(crate) fn image_references(html: &str) -> impl Iterator<Item = (String, String)> + '_ {
    let mut cursor = 0;
    let mut scanner = MarkupScanner::new(html);
    std::iter::from_fn(move || {
        while let Some(relative) = html[cursor..].find('<') {
            let start = cursor + relative;
            let Some((piece, len)) = scanner.markup_at(start) else {
                cursor = start + 1;
                continue;
            };
            cursor = start + len;
            if let Piece::Tag(tag, _) = piece
                && tag.name == "img"
                && !tag.closing
                && let Some(Inline::Image { dest, alt, .. }) = image_from_tag(&tag)
            {
                return Some((dest, alt));
            }
        }
        None
    })
}

/// Serialize one attribute value without exposing quotes or entity spellings
/// to another round of parsing. Callers preserve every surrounding source byte.
pub(crate) fn attribute_value(destination: &str) -> String {
    let mut out = String::with_capacity(destination.len() + 2);
    out.push('"');
    push_escaped(destination, &mut out);
    out.push('"');
    out
}

pub(crate) fn attribute_content(destination: &str) -> String {
    let mut out = String::with_capacity(destination.len());
    push_escaped(destination, &mut out);
    out
}

/// Rewrite supported URL attributes using the same tokenizer and entity
/// decoding as safe HTML rendering. Comments, unsupported attributes, author
/// markup and unchanged values stay byte-for-byte intact. Failed callbacks
/// leave the caller's source untouched.
fn rewrite_urls<E>(
    html: &str,
    mut rewrite: impl FnMut(&str, UrlKind) -> Result<Option<String>, E>,
) -> Result<Option<String>, E> {
    let mut out = String::new();
    let mut last = 0;
    for span in url_spans(html) {
        if let Some(replacement) = rewrite(&span.destination, span.kind)?
            && replacement != span.destination
        {
            out.push_str(&html[last..span.range.start]);
            out.push_str(&attribute_value(&replacement));
            last = span.range.end;
        }
    }
    if last == 0 {
        Ok(None)
    } else {
        out.push_str(&html[last..]);
        Ok(Some(out))
    }
}

#[cfg(feature = "cli")]
pub(crate) fn rewrite_image_sources<E>(
    html: &str,
    mut rewrite: impl FnMut(&str) -> Result<Option<String>, E>,
) -> Result<Option<String>, E> {
    rewrite_urls(html, |destination, kind| match kind {
        UrlKind::Image => rewrite(destination),
        UrlKind::Link => Ok(None),
    })
}

/// Visit Markdown and supported raw HTML destinations without lowering HTML
/// or changing the document's block structure. Book PDF navigation relies on
/// those chapter boundaries until its final rendering pass.
pub(crate) fn visit_destinations(
    blocks: &mut [Block],
    visit: &mut impl FnMut(&mut String, UrlKind),
) {
    fn html(raw: &mut String, visit: &mut impl FnMut(&mut String, UrlKind)) {
        let changed = rewrite_urls(raw, |destination, kind| {
            let mut value = destination.to_owned();
            visit(&mut value, kind);
            Ok::<_, std::convert::Infallible>(Some(value))
        });
        if let Ok(Some(changed)) = changed {
            *raw = changed;
        }
    }

    fn inlines(nodes: &mut [Inline], visit: &mut impl FnMut(&mut String, UrlKind)) {
        for node in nodes {
            match node {
                Inline::Link { dest, content, .. } => {
                    visit(dest, UrlKind::Link);
                    inlines(content, visit);
                }
                Inline::Image { dest, .. } => visit(dest, UrlKind::Image),
                Inline::Html(raw) => html(raw, visit),
                Inline::Emphasis(content)
                | Inline::Strong(content)
                | Inline::Strikethrough(content) => inlines(content, visit),
                _ => {}
            }
        }
    }

    for block in blocks {
        match block {
            Block::Paragraph(content)
            | Block::Heading {
                inlines: content, ..
            } => {
                inlines(content, visit);
            }
            Block::HtmlBlock(raw) => html(raw, visit),
            Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                visit_destinations(inner, visit);
            }
            Block::List(list) => {
                for item in &mut list.items {
                    visit_destinations(&mut item.blocks, visit);
                }
            }
            Block::Table(table) => {
                for cell in table.head.iter_mut().chain(table.rows.iter_mut().flatten()) {
                    inlines(cell, visit);
                }
            }
            Block::DefinitionList(items) => {
                for item in items {
                    for content in item.terms.iter_mut().chain(&mut item.definitions) {
                        inlines(content, visit);
                    }
                }
            }
            _ => {}
        }
    }
}

fn tag(name: String, closing: bool, self_closing: bool, attrs: Vec<(String, String)>) -> Tag {
    Tag {
        name,
        closing,
        self_closing,
        attrs,
    }
}

// The existing HTML entity grammar admits at most 32 bytes between '&' and
// ';'. Bound the search itself, not just the length of a discovered candidate:
// repeated unterminated ampersands must never rescan the remaining document.
const MAX_ENTITY_BODY_BYTES: usize = 32;

#[cfg(test)]
std::thread_local! {
    static ENTITY_SEARCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn entity_end(after_ampersand: &str) -> Option<usize> {
    after_ampersand
        .as_bytes()
        .iter()
        .take(MAX_ENTITY_BODY_BYTES + 1)
        .position(|&byte| {
            #[cfg(test)]
            ENTITY_SEARCH_BYTES.with(|work| work.set(work.get().saturating_add(1)));
            byte == b';'
        })
        .filter(|&end| end > 0)
}

/// Decode HTML character references (named, decimal and hexadecimal).
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = entity_end(after).and_then(|semi| {
            let body = &after[..semi];
            let value =
                if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
                    numeric_reference(hex, 16)
                } else if let Some(dec) = body.strip_prefix('#') {
                    numeric_reference(dec, 10)
                } else {
                    crate::parse::entities::lookup(body).map(str::to_string)
                };
            value.map(|value| (value, semi + 1))
        });
        match decoded {
            Some((value, consumed)) => {
                out.push_str(&value);
                rest = &after[consumed..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod entity_bounds_tests {
    use super::{ENTITY_SEARCH_BYTES, MAX_ENTITY_BODY_BYTES, decode_entities, entity_end};

    #[test]
    fn repeated_invalid_entities_have_linear_candidate_search_work() {
        for count in [2, 32, 4096] {
            for (source, expected) in [
                ("&".repeat(count), "&".repeat(count)),
                (
                    format!("{};", "&".repeat(count)),
                    format!("{};", "&".repeat(count)),
                ),
                (
                    format!("{}&amp;", "&bad".repeat(count)),
                    format!("{}&", "&bad".repeat(count)),
                ),
            ] {
                ENTITY_SEARCH_BYTES.with(|work| work.set(0));
                assert_eq!(decode_entities(&source), expected);
                let work = ENTITY_SEARCH_BYTES.with(std::cell::Cell::get);
                assert!(
                    work <= source.len() * (MAX_ENTITY_BODY_BYTES + 1),
                    "entity scans examined {work} bytes for {} source bytes",
                    source.len()
                );
                assert!(work > 0, "the fixture must exercise candidate searches");
            }
        }
    }

    #[test]
    fn bounded_search_keeps_first_semicolon_and_utf8_boundaries() {
        assert_eq!(entity_end(";amp;"), None);
        assert_eq!(entity_end("amp;later;"), Some(3));
        assert_eq!(entity_end(&format!("{};", "x".repeat(32))), Some(32));
        assert_eq!(entity_end(&format!("{};", "x".repeat(33))), None);
        // The search window may end within a multibyte scalar, but slicing is
        // done only at an actual ASCII semicolon, which is a UTF-8 boundary.
        assert_eq!(entity_end(&format!("{}é;", "x".repeat(31))), None);
        assert_eq!(entity_end(&format!("{}é;", "x".repeat(30))), Some(32));
    }
}

fn numeric_reference(digits: &str, radix: u32) -> Option<String> {
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    let value = u32::from_str_radix(digits, radix).ok()?;
    let ch = if value == 0 {
        '\u{FFFD}'
    } else {
        char::from_u32(value).unwrap_or('\u{FFFD}')
    };
    Some(ch.to_string())
}

// ---------------------------------------------------------------------------
// Inline lowering
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineRole {
    Strong,
    Emphasis,
    Strike,
    Code,
    Link,
    Quote,
    /// `<sup>`/`<sub>`: digit-only content becomes Unicode super/subscript
    /// digits (x², H₂O), which every bundled face carries; anything else
    /// keeps its plain text.
    Superscript,
    Subscript,
    /// Keep the content, drop the tag.
    Transparent,
}

fn inline_role(name: &str) -> Option<InlineRole> {
    Some(match name {
        "b" | "strong" => InlineRole::Strong,
        "i" | "em" | "cite" | "var" | "dfn" => InlineRole::Emphasis,
        "s" | "del" | "strike" => InlineRole::Strike,
        "code" | "kbd" | "samp" | "tt" => InlineRole::Code,
        "a" => InlineRole::Link,
        "q" => InlineRole::Quote,
        "sup" => InlineRole::Superscript,
        "sub" => InlineRole::Subscript,
        "span" | "small" | "big" | "u" | "ins" | "mark" | "abbr" | "font" | "time" | "picture"
        | "nobr" | "bdi" | "bdo" | "data" | "label" | "center" | "p" | "div" | "summary"
        | "details" | "figure" | "figcaption" => InlineRole::Transparent,
        _ => return None,
    })
}

/// Void elements and harmless elements whose tag is simply dropped.
fn is_dropped_inline_tag(name: &str) -> bool {
    matches!(name, "wbr" | "source" | "track" | "col" | "colgroup")
}

struct Frame {
    name: String,
    role: InlineRole,
    link: Option<(String, Option<String>)>,
    children: Vec<Inline>,
}

struct InlineBuilder {
    root: Vec<Inline>,
    stack: Vec<Frame>,
}

impl InlineBuilder {
    fn new() -> Self {
        Self {
            root: Vec::new(),
            stack: Vec::new(),
        }
    }

    fn current(&mut self) -> &mut Vec<Inline> {
        match self.stack.last_mut() {
            Some(frame) => &mut frame.children,
            None => &mut self.root,
        }
    }

    fn push(&mut self, inline: Inline) {
        let current = self.current();
        if let (Inline::Text(text), Some(Inline::Text(last))) = (&inline, current.last_mut()) {
            last.push_str(text);
            return;
        }
        current.push(inline);
    }

    fn extend(&mut self, inlines: Vec<Inline>) {
        for inline in inlines {
            self.push(inline);
        }
    }

    /// Feed one raw-HTML inline node (normally a single tag).
    fn html(&mut self, raw: &str) {
        for piece in pieces(raw) {
            match piece {
                Piece::Ignorable => {}
                Piece::Text(text) => self.push(Inline::Text(decode_entities(text))),
                Piece::Tag(tag, source) => self.tag(&tag, source),
            }
        }
    }

    fn tag(&mut self, tag: &Tag, source: &str) {
        match tag.name.as_str() {
            "br" => {
                if !tag.closing {
                    self.push(Inline::HardBreak);
                }
                return;
            }
            "img" => {
                if !tag.closing
                    && let Some(image) = image_from_tag(tag)
                {
                    self.push(image);
                }
                return;
            }
            "hr" => return,
            name if is_dropped_inline_tag(name) => return,
            _ => {}
        }
        let Some(role) = inline_role(&tag.name) else {
            // Unknown or unsafe: stays raw, so renderers escape it visibly.
            self.push(Inline::Html(source.to_string()));
            return;
        };
        if tag.closing {
            self.close(&tag.name);
        } else if !tag.self_closing && self.stack.len() < MAX_HTML_NESTING {
            let link = if role == InlineRole::Link {
                tag.attr("href").map(|href| {
                    (
                        href.trim().to_string(),
                        tag.attr("title").map(str::to_string),
                    )
                })
            } else {
                None
            };
            self.stack.push(Frame {
                name: tag.name.clone(),
                role,
                link,
                children: Vec::new(),
            });
        }
    }

    fn close(&mut self, name: &str) {
        let Some(pos) = self.stack.iter().rposition(|frame| frame.name == name) else {
            return; // A stray close tag has nothing to end.
        };
        while self.stack.len() > pos {
            self.finish_top();
        }
    }

    fn finish_top(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let lowered = finish_frame(frame);
        self.extend(lowered);
    }

    fn finish(mut self) -> Vec<Inline> {
        while !self.stack.is_empty() {
            self.finish_top();
        }
        self.root
    }
}

fn finish_frame(frame: Frame) -> Vec<Inline> {
    let children = frame.children;
    if children.is_empty() {
        return Vec::new();
    }
    match frame.role {
        InlineRole::Strong => vec![Inline::Strong(children)],
        InlineRole::Emphasis => vec![Inline::Emphasis(children)],
        InlineRole::Strike => vec![Inline::Strikethrough(children)],
        InlineRole::Code => {
            let mut text = String::new();
            plain_text(&children, &mut text);
            vec![Inline::Code(text)]
        }
        InlineRole::Link => match frame.link {
            Some((dest, title)) if !dest.is_empty() => vec![Inline::Link {
                dest,
                title,
                content: children,
            }],
            _ => children,
        },
        InlineRole::Quote => {
            let mut out = Vec::with_capacity(children.len() + 2);
            out.push(Inline::Text("\u{201c}".to_string()));
            out.extend(children);
            out.push(Inline::Text("\u{201d}".to_string()));
            out
        }
        InlineRole::Superscript | InlineRole::Subscript => {
            let superscript = frame.role == InlineRole::Superscript;
            let mut text = String::new();
            plain_text(&children, &mut text);
            let digits = text.trim();
            if !digits.is_empty()
                && digits.len() <= 16
                && digits.bytes().all(|b| b.is_ascii_digit())
            {
                let shifted: String = digits
                    .bytes()
                    .map(|digit| script_digit(digit - b'0', superscript))
                    .collect();
                vec![Inline::Text(shifted)]
            } else {
                children
            }
        }
        InlineRole::Transparent => children,
    }
}

fn script_digit(digit: u8, superscript: bool) -> char {
    const SUPER: [char; 10] = [
        '\u{2070}', '\u{B9}', '\u{B2}', '\u{B3}', '\u{2074}', '\u{2075}', '\u{2076}', '\u{2077}',
        '\u{2078}', '\u{2079}',
    ];
    let index = usize::from(digit.min(9));
    if superscript {
        SUPER[index]
    } else {
        char::from_u32(0x2080 + u32::from(digit.min(9))).unwrap_or('0')
    }
}

fn image_from_tag(tag: &Tag) -> Option<Inline> {
    let src = tag.attr("src")?.trim();
    if src.is_empty() {
        return None;
    }
    Some(Inline::Image {
        dest: src.to_string(),
        title: tag.attr("title").map(str::to_string),
        alt: tag.attr("alt").unwrap_or_default().to_string(),
    })
}

fn plain_text(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text) | Inline::Code(text) | Inline::Math(text) => out.push_str(text),
            Inline::DisplayMath(text) | Inline::Html(text) => out.push_str(text),
            Inline::Emphasis(children)
            | Inline::Strong(children)
            | Inline::Strikethrough(children) => plain_text(children, out),
            Inline::Link { content, .. } => plain_text(content, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
            Inline::FootnoteRef { id } => {
                out.push_str("[^");
                out.push_str(id);
                out.push(']');
            }
        }
    }
}

fn lower_inlines(inlines: &[Inline]) -> Vec<Inline> {
    let mut builder = InlineBuilder::new();
    feed_inlines(&mut builder, inlines);
    builder.finish()
}

fn feed_inlines(builder: &mut InlineBuilder, inlines: &[Inline]) {
    for inline in inlines {
        match inline {
            Inline::Html(raw) => builder.html(raw),
            Inline::Emphasis(children) => builder.push(Inline::Emphasis(lower_inlines(children))),
            Inline::Strong(children) => builder.push(Inline::Strong(lower_inlines(children))),
            Inline::Strikethrough(children) => {
                builder.push(Inline::Strikethrough(lower_inlines(children)));
            }
            Inline::Link {
                dest,
                title,
                content,
            } => builder.push(Inline::Link {
                dest: dest.clone(),
                title: title.clone(),
                content: lower_inlines(content),
            }),
            other => builder.push(other.clone()),
        }
    }
}

fn is_blank_inline(inline: &Inline) -> bool {
    match inline {
        Inline::Text(text) => text.trim().is_empty(),
        Inline::SoftBreak | Inline::HardBreak => true,
        _ => false,
    }
}

fn has_visible_content(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| !is_blank_inline(inline))
}

/// Drop leading/trailing whitespace and breaks a removed tag or comment left
/// at a paragraph edge.
fn trim_inlines(mut inlines: Vec<Inline>) -> Vec<Inline> {
    // Compact the surviving suffix once. Removing each leading break/text
    // separately shifts the whole Vec repeatedly on otherwise tiny HTML.
    let leading = inlines
        .iter()
        .take_while(|inline| is_blank_inline(inline))
        .count();
    inlines.drain(..leading);
    while inlines.last().is_some_and(is_blank_inline) {
        inlines.pop();
    }
    if let Some(Inline::Text(text)) = inlines.first_mut() {
        let trimmed = text.trim_start().len();
        text.drain(..text.len() - trimmed);
    }
    if let Some(Inline::Text(text)) = inlines.last_mut() {
        text.truncate(text.trim_end().len());
    }
    inlines
}

// ---------------------------------------------------------------------------
// Block lowering
// ---------------------------------------------------------------------------

enum Container {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Item(Vec<Block>),
    Table {
        before: Vec<Block>,
        rows: Vec<table_spans::Row>,
        row: Option<table_spans::Row>,
        group: usize,
        section: Option<String>,
        footer: bool,
    },
    Cell(table_spans::Cell),
}

impl Container {
    fn tag_name(&self) -> &'static str {
        match self {
            Self::Root(_) => "",
            Self::Quote(_) => "blockquote",
            Self::List { ordered: true, .. } => "ol",
            Self::List { ordered: false, .. } => "ul",
            Self::Item(_) => "li",
            Self::Table { .. } => "table",
            Self::Cell(_) => "td",
        }
    }
}

struct BlockBuilder<'a> {
    stack: Vec<Container>,
    padding_budget: Option<&'a mut LoweringBudget>,
    /// Raw inline nodes of the paragraph being collected.
    para: Vec<Inline>,
    heading: Option<u8>,
    summary: bool,
    pre: Option<String>,
}

impl<'a> BlockBuilder<'a> {
    fn new(padding_budget: Option<&'a mut LoweringBudget>) -> Self {
        Self {
            stack: vec![Container::Root(Vec::new())],
            padding_budget,
            para: Vec::new(),
            heading: None,
            summary: false,
            pre: None,
        }
    }

    fn push_block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(Container::Root(blocks) | Container::Quote(blocks) | Container::Item(blocks)) => {
                blocks.push(block);
            }
            Some(Container::Cell(cell)) => append_cell_block(block, &mut cell.inlines),
            Some(Container::Table { before, .. }) => before.push(block),
            Some(Container::List { items, .. }) => items.push(ListItem {
                task: None,
                blocks: vec![block],
            }),
            None => {}
        }
    }

    fn flush(&mut self) {
        let raw = std::mem::take(&mut self.para);
        let heading = self.heading.take();
        let summary = std::mem::replace(&mut self.summary, false);
        let inlines = trim_inlines(lower_inlines(&raw));
        if !has_visible_content(&inlines) {
            return;
        }
        let block = match heading {
            Some(level) => Block::Heading { level, inlines },
            None if summary => Block::Paragraph(vec![Inline::Strong(inlines)]),
            None => Block::Paragraph(inlines),
        };
        self.push_block(block);
    }

    fn text(&mut self, text: &str) {
        if let Some(pre) = &mut self.pre {
            pre.push_str(&decode_entities(text));
            return;
        }
        // HTML collapses whitespace runs, including newlines, to one space.
        let mut collapsed = String::with_capacity(text.len());
        let mut in_space = false;
        for ch in decode_entities(text).chars() {
            if ch.is_ascii_whitespace() {
                if !in_space {
                    collapsed.push(' ');
                }
                in_space = true;
            } else {
                collapsed.push(ch);
                in_space = false;
            }
        }
        if collapsed.trim().is_empty() && self.para.is_empty() {
            return;
        }
        if let Some(Inline::Text(last)) = self.para.last_mut() {
            last.push_str(&collapsed);
        } else {
            self.para.push(Inline::Text(collapsed));
        }
    }

    fn tag(&mut self, tag: &Tag, source: &str) {
        let name = tag.name.as_str();
        if self.pre.is_some() {
            if name == "pre" && tag.closing {
                let code = self.pre.take().unwrap_or_default();
                let code = code.strip_prefix('\n').unwrap_or(&code).to_string();
                self.push_block(Block::CodeBlock { lang: None, code });
            }
            return;
        }
        match name {
            "p" | "div" | "center" | "section" | "article" | "header" | "footer" | "main"
            | "nav" | "aside" | "figure" | "figcaption" | "address" | "hgroup" | "details"
            | "caption" | "dl" | "dt" | "dd" => self.flush(),
            "thead" | "tbody" | "tfoot" => self.table_section(tag),
            "summary" => {
                self.flush();
                self.summary = !tag.closing;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                if !tag.closing {
                    self.heading = name[1..].parse().ok();
                }
            }
            "hr" => {
                self.flush();
                self.push_block(Block::ThematicBreak);
            }
            "pre" => {
                if !tag.closing {
                    self.flush();
                    self.pre = Some(String::new());
                }
            }
            "blockquote" => {
                self.flush();
                if tag.closing {
                    self.close_container("blockquote");
                } else if self.stack.len() < MAX_HTML_NESTING {
                    self.stack.push(Container::Quote(Vec::new()));
                }
            }
            "ul" | "ol" => {
                self.flush();
                if tag.closing {
                    self.close_container(if name == "ol" { "ol" } else { "ul" });
                } else if self.stack.len() < MAX_HTML_NESTING {
                    self.stack.push(Container::List {
                        ordered: name == "ol",
                        start: tag
                            .attr("start")
                            .and_then(|start| start.trim().parse().ok())
                            .unwrap_or(1),
                        items: Vec::new(),
                    });
                }
            }
            "li" => {
                self.flush();
                if matches!(self.stack.last(), Some(Container::Item(_))) {
                    self.pop_container();
                }
                if !tag.closing && matches!(self.stack.last(), Some(Container::List { .. })) {
                    self.stack.push(Container::Item(Vec::new()));
                }
            }
            "table" => {
                self.flush();
                if tag.closing {
                    self.close_container("table");
                } else if self.stack.len() < MAX_HTML_NESTING {
                    self.stack.push(Container::Table {
                        before: Vec::new(),
                        rows: Vec::new(),
                        row: None,
                        group: 0,
                        section: None,
                        footer: false,
                    });
                }
            }
            "tr" => {
                self.flush();
                self.finish_table_row();
                if !tag.closing
                    && let Some(Container::Table {
                        row, group, footer, ..
                    }) = self.stack.last_mut()
                {
                    *row = Some(table_spans::Row::new(*group, *footer));
                }
            }
            "td" | "th" => {
                self.flush();
                if matches!(self.stack.last(), Some(Container::Cell(_))) {
                    self.pop_container();
                }
                if !tag.closing && matches!(self.stack.last(), Some(Container::Table { .. })) {
                    self.stack
                        .push(Container::Cell(table_spans::Cell::new(&tag.attrs)));
                }
            }
            _ => self.para.push(Inline::Html(source.to_string())),
        }
    }

    /// Close only the nearest table's descendants. Nested tables own their
    /// own cells/groups; a missing row or cell end tag cannot change the outer
    /// table's span occupation.
    fn finish_table_row(&mut self) {
        let Some(table) = self
            .stack
            .iter()
            .rposition(|container| matches!(container, Container::Table { .. }))
        else {
            return;
        };
        while self.stack.len() > table + 1 {
            self.pop_container();
        }
        if let Some(Container::Table { rows, row, .. }) = self.stack.last_mut()
            && let Some(done) = row.take()
        {
            rows.push(done);
        }
    }

    fn table_section(&mut self, tag: &Tag) {
        let Some(table) = self
            .stack
            .iter()
            .rposition(|container| matches!(container, Container::Table { .. }))
        else {
            self.flush();
            return;
        };
        // Stray group closes are ignored, like the existing unmatched
        // container closes. They must not terminate another group's rowspan=0.
        if tag.closing
            && let Container::Table { section, .. } = &self.stack[table]
            && section.as_deref() != Some(tag.name.as_str())
        {
            return;
        }
        self.flush();
        self.finish_table_row();
        if let Some(Container::Table {
            group,
            section,
            footer,
            ..
        }) = self.stack.last_mut()
        {
            *group += 1;
            *section = (!tag.closing).then(|| tag.name.clone());
            *footer = !tag.closing && tag.name == "tfoot";
        }
    }

    fn close_container(&mut self, name: &str) {
        let Some(pos) = self
            .stack
            .iter()
            .rposition(|container| container.tag_name() == name)
        else {
            return;
        };
        while self.stack.len() > pos {
            self.pop_container();
        }
    }

    fn pop_container(&mut self) {
        if self.stack.len() <= 1 {
            return;
        }
        let Some(container) = self.stack.pop() else {
            return;
        };
        match container {
            Container::Root(_) => {}
            Container::Quote(blocks) => {
                if !blocks.is_empty() {
                    self.push_block(Block::BlockQuote(blocks));
                }
            }
            Container::Item(blocks) => {
                if let Some(Container::List { items, .. }) = self.stack.last_mut() {
                    items.push(ListItem { task: None, blocks });
                } else {
                    for block in blocks {
                        self.push_block(block);
                    }
                }
            }
            Container::List {
                ordered,
                start,
                items,
            } => {
                if !items.is_empty() {
                    self.push_block(Block::List(List {
                        ordered,
                        start,
                        tight: true,
                        items,
                    }));
                }
            }
            Container::Cell(mut cell) => {
                cell.inlines = merge_texts(cell.inlines);
                if let Some(Container::Table {
                    row, group, footer, ..
                }) = self.stack.last_mut()
                {
                    row.get_or_insert_with(|| table_spans::Row::new(*group, *footer))
                        .cells
                        .push(cell);
                }
            }
            Container::Table {
                before,
                mut rows,
                row,
                ..
            } => {
                for block in before {
                    self.push_block(block);
                }
                if let Some(row) = row {
                    rows.push(row);
                }
                for block in
                    table_blocks_from_spanned_rows(rows, self.padding_budget.as_deref_mut())
                {
                    self.push_block(block);
                }
            }
        }
    }

    fn finish(mut self) -> Vec<Block> {
        if let Some(code) = self.pre.take() {
            self.push_block(Block::CodeBlock { lang: None, code });
        }
        self.flush();
        while self.stack.len() > 1 {
            self.pop_container();
        }
        match self.stack.pop() {
            Some(Container::Root(blocks)) => blocks,
            _ => Vec::new(),
        }
    }
}

/// Coalesce adjacent text nodes, the canonical form the inline builder emits.
fn merge_texts(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        if let (Inline::Text(text), Some(Inline::Text(last))) = (&inline, out.last_mut()) {
            last.push_str(text);
            continue;
        }
        out.push(inline);
    }
    out
}

fn table_blocks_from_spanned_rows(
    rows: Vec<table_spans::Row>,
    budget: Option<&mut LoweringBudget>,
) -> Vec<Block> {
    if !table_spans::has_spans(&rows) {
        return table_blocks_from_rows(table_spans::source_rows(rows), budget);
    }
    match table_spans::plan(&rows, MAX_TABLE_PADDING_CELLS) {
        Some(mut plan) if plan.columns > 0 => {
            // Planning has already checked both sums, but retain checked
            // arithmetic at this allocation boundary for native and wasm32.
            let padding = rows
                .iter()
                .try_fold(0usize, |count, row| count.checked_add(row.cells.len()))
                .and_then(|source_cells| {
                    plan.columns
                        .checked_mul(rows.len())?
                        .checked_sub(source_cells)
                });
            if padding.is_some_and(|padding| claim_table_padding(budget, padding)) {
                // The grid is already rectangular; do not charge it twice.
                let spans = plan.column_spans(&rows);
                let row_spans = std::mem::take(&mut plan.row_spans);
                let mut blocks = table_blocks_from_rows(plan.into_grid(rows), None);
                if let [Block::Table(table)] = blocks.as_mut_slice() {
                    table.col_spans = spans;
                    table.row_spans = row_spans;
                }
                blocks
            } else {
                table_rows_as_paragraphs(table_spans::source_rows(rows))
            }
        }
        _ => table_rows_as_paragraphs(table_spans::source_rows(rows)),
    }
}

fn table_rows_as_paragraphs(rows: Vec<Vec<Vec<Inline>>>) -> Vec<Block> {
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let inlines = table_row_inlines(row);
            // The ordinary native table treats its first row as a header.
            // Retain that distinction without synthesizing another grid.
            Block::Paragraph(if index == 0 {
                vec![Inline::Strong(inlines)]
            } else {
                inlines
            })
        })
        .collect()
}

fn table_blocks_from_rows(
    mut rows: Vec<Vec<Vec<Inline>>>,
    budget: Option<&mut LoweringBudget>,
) -> Vec<Block> {
    let Some(columns) = rows
        .iter()
        .map(Vec::len)
        .max()
        .filter(|&columns| columns > 0)
    else {
        return Vec::new();
    };
    // Preflight the complete table before resizing any row. In particular,
    // a late wide row must not retroactively expand every preceding row.
    // Subtracting from the fixed budget also avoids an overflowing sum on
    // both native and wasm32 hosts.
    let remaining = rows
        .iter()
        .try_fold(MAX_TABLE_PADDING_CELLS, |remaining, row| {
            remaining.checked_sub(columns - row.len())
        });
    let Some(remaining) = remaining else {
        return table_rows_as_paragraphs(rows);
    };
    if !claim_table_padding(budget, MAX_TABLE_PADDING_CELLS - remaining) {
        return table_rows_as_paragraphs(rows);
    }
    for row in &mut rows {
        row.resize_with(columns, Vec::new);
    }
    let mut rows = rows.into_iter();
    let Some(head) = rows.next() else {
        return Vec::new();
    };
    vec![Block::Table(Table {
        col_spans: Vec::new(),
        row_spans: Vec::new(),
        align: vec![Align::None; columns],
        head,
        rows: rows.collect(),
    })]
}

/// Flatten only the cells present in the source. Empty authored cells retain
/// separators; absent cells never create new text or allocations. Reuse this
/// for nested tables so both bounded representations preserve the same inline
/// styles, links, images, code and hard breaks.
fn table_row_inlines(row: Vec<Vec<Inline>>) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for (index, cell) in row.into_iter().enumerate() {
        if index != 0 {
            inlines.push(Inline::Text(" | ".to_string()));
        }
        inlines.extend(cell);
    }
    merge_texts(inlines)
}

/// A table cell has an inline-only AST, but supported HTML may place complete
/// blocks inside it. Retain their content and inline semantics in reading order:
/// hard breaks separate blocks/list items/table rows, and visible separators
/// distinguish nested cells. The HTML container limit bounds this recursion.
fn append_cell_block(block: Block, out: &mut Vec<Inline>) {
    match block {
        Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
            append_cell_inlines(inlines, out);
        }
        Block::CodeBlock { code, .. } => {
            let mut inlines = Vec::new();
            for line in code.lines() {
                if !inlines.is_empty() {
                    inlines.push(Inline::HardBreak);
                }
                // Inline code keeps spaces literal in the PDF/SVG text paths.
                // An empty code node retains the position of an empty line.
                inlines.push(Inline::Code(line.to_string()));
            }
            append_cell_inlines(inlines, out);
        }
        Block::BlockQuote(blocks) | Block::FootnoteDefinition { blocks, .. } => {
            for block in blocks {
                append_cell_block(block, out);
            }
        }
        Block::List(list) => {
            for (index, item) in list.items.into_iter().enumerate() {
                let mut inlines = Vec::new();
                for block in item.blocks {
                    append_cell_block(block, &mut inlines);
                }
                let marker = match item.task {
                    Some(true) => "[x] ".to_string(),
                    Some(false) => "[ ] ".to_string(),
                    None if list.ordered => {
                        format!("{}. ", list.start.saturating_add(index as u64))
                    }
                    None => "\u{2022} ".to_string(),
                };
                inlines.insert(0, Inline::Text(marker));
                append_cell_inlines(inlines, out);
            }
        }
        Block::Table(table) => {
            for row in std::iter::once(table.head).chain(table.rows) {
                append_cell_inlines(table_row_inlines(row), out);
            }
        }
        Block::DefinitionList(items) => {
            for item in items {
                for term in item.terms {
                    append_cell_inlines(vec![Inline::Strong(term)], out);
                }
                for definition in item.definitions {
                    append_cell_inlines(definition, out);
                }
            }
        }
        Block::MathBlock(math) => append_cell_inlines(vec![Inline::DisplayMath(math)], out),
        Block::HtmlBlock(html) => append_cell_inlines(vec![Inline::Text(html)], out),
        Block::ThematicBreak => {
            append_cell_inlines(vec![Inline::Text("\u{2014}".to_string())], out);
        }
        Block::PageBreak => cell_break(out),
    }
}

fn append_cell_inlines(inlines: Vec<Inline>, out: &mut Vec<Inline>) {
    if !inlines.is_empty() {
        cell_break(out);
        out.extend(inlines);
    }
}

fn cell_break(out: &mut Vec<Inline>) {
    if !out.is_empty() && !matches!(out.last(), Some(Inline::HardBreak)) {
        out.push(Inline::HardBreak);
    }
}

fn lower_html_block(html: &str) -> Vec<Block> {
    lower_html_block_with_budget(html, None)
}

fn lower_html_block_with_budget(html: &str, budget: Option<&mut LoweringBudget>) -> Vec<Block> {
    let mut builder = BlockBuilder::new(budget);
    for piece in pieces(html) {
        match piece {
            Piece::Ignorable => {}
            Piece::Text(text) => builder.text(text),
            Piece::Tag(tag, source) => builder.tag(&tag, source),
        }
        if builder
            .padding_budget
            .as_ref()
            .is_some_and(|budget| budget.exhausted)
        {
            return Vec::new();
        }
    }
    builder.finish()
}

// ---------------------------------------------------------------------------
// HTML output: balanced allowlist sanitizer
// ---------------------------------------------------------------------------

/// What a URL attribute points at, so the host applies its matching policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlKind {
    Link,
    Image,
}

/// An element HTML output may keep, GitHub-style, with its void-ness.
fn allowed_element(name: &str) -> Option<(&'static str, bool)> {
    const CONTAINERS: &[&str] = &[
        "a",
        "abbr",
        "b",
        "bdi",
        "bdo",
        "blockquote",
        "caption",
        "center",
        "cite",
        "code",
        "dd",
        "del",
        "details",
        "dfn",
        "div",
        "dl",
        "dt",
        "em",
        "figcaption",
        "figure",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "i",
        "ins",
        "kbd",
        "li",
        "mark",
        "ol",
        "p",
        "picture",
        "pre",
        "q",
        "rp",
        "rt",
        "ruby",
        "s",
        "samp",
        "small",
        "span",
        "strike",
        "strong",
        "sub",
        "summary",
        "sup",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "time",
        "tr",
        "tt",
        "u",
        "ul",
        "var",
    ];
    const VOIDS: &[&str] = &["br", "hr", "img", "wbr"];
    if let Some(&tag) = CONTAINERS.iter().find(|&&tag| tag == name) {
        return Some((tag, false));
    }
    VOIDS
        .iter()
        .find(|&&tag| tag == name)
        .map(|&tag| (tag, true))
}

/// Tags that are dropped silently (their content, if any, is kept): media
/// sources a `<picture>` falls back from, and table column metadata.
fn dropped_element(name: &str) -> bool {
    matches!(name, "source" | "track" | "col" | "colgroup")
}

fn is_digits(value: &str, allow_percent: bool) -> bool {
    let digits = if allow_percent {
        value.strip_suffix('%').unwrap_or(value)
    } else {
        value
    };
    !digits.is_empty() && digits.len() <= 6 && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Escape text content: markup characters only, quotes stay literal.
fn push_escaped_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// Escape an attribute value (also quotes).
fn push_escaped(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}

/// Raw HTML that HTML output keeps as live markup when raw passthrough is
/// off. The allowlisted elements and attributes are re-serialized from the
/// parsed tag (never copied), every URL goes through the host's policy,
/// text is entity-decoded and re-escaped, and any other tag is escaped as
/// visible text. Open elements are tracked so a container (paragraph, list
/// item, document) can close whatever its raw HTML left open: the output is
/// always balanced, and a stray closing tag can never end markup the
/// renderer itself opened.
#[derive(Debug, Default)]
pub(crate) struct Sanitizer {
    // Suppressed nested anchors still occupy a stack slot, so their closing
    // tag cannot close the real outer anchor or steal its following content.
    open: Vec<(&'static str, bool)>,
}

impl Sanitizer {
    /// Current open-element depth, the base a container later closes to.
    pub(crate) fn depth(&self) -> usize {
        self.open.len()
    }

    /// Whether sanitized markup currently owns an anchor. Generated Markdown
    /// links and note marks must not open another anchor inside it.
    pub(crate) fn has_open_link(&self) -> bool {
        self.open.iter().any(|&(name, _)| name == "a")
    }

    /// Close every element opened above `base`.
    pub(crate) fn close_to(&mut self, base: usize, out: &mut String) {
        while self.open.len() > base {
            if let Some((name, true)) = self.open.pop() {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
        }
    }

    /// True when `raw` holds any element the sanitizer keeps as markup.
    pub(crate) fn keeps_markup(raw: &str) -> bool {
        pieces(raw).iter().any(
            |piece| matches!(piece, Piece::Tag(tag, _) if allowed_element(&tag.name).is_some()),
        )
    }

    /// Sanitize `raw` into `out`. Closing tags may only end elements opened
    /// above `base`. `url` writes a vetted, escaped URL and returns true, or
    /// returns false to drop the attribute.
    pub(crate) fn feed(
        &mut self,
        raw: &str,
        base: usize,
        out: &mut String,
        url: &mut dyn FnMut(&str, UrlKind, &mut String) -> bool,
    ) {
        self.feed_with_link_context(raw, base, false, out, url);
    }

    /// Preserve an enclosing renderer-owned link while retaining the contents
    /// and balanced closing tags of sanitized markup inside its label.
    pub(crate) fn feed_with_link_context(
        &mut self,
        raw: &str,
        base: usize,
        in_link: bool,
        out: &mut String,
        url: &mut dyn FnMut(&str, UrlKind, &mut String) -> bool,
    ) {
        for piece in pieces(raw) {
            match piece {
                Piece::Ignorable => {}
                Piece::Text(text) => push_escaped_text(&decode_entities(text), out),
                Piece::Tag(tag, source) => self.tag(&tag, source, base, in_link, out, url),
            }
        }
    }

    fn tag(
        &mut self,
        tag: &Tag,
        source: &str,
        base: usize,
        in_link: bool,
        out: &mut String,
        url: &mut dyn FnMut(&str, UrlKind, &mut String) -> bool,
    ) {
        if dropped_element(&tag.name) {
            return;
        }
        let Some((name, void)) = allowed_element(&tag.name) else {
            push_escaped_text(source, out);
            return;
        };
        if tag.closing {
            if void {
                return;
            }
            let floor = base.min(self.open.len());
            if let Some(pos) = self.open[floor..]
                .iter()
                .rposition(|&(open, _)| open == name)
            {
                self.close_to(floor + pos, out);
            }
            return;
        }
        if name == "img" {
            let Some(src) = tag.attr("src").map(str::trim).filter(|src| !src.is_empty()) else {
                return;
            };
            let mut attrs = String::new();
            attrs.push_str(" src=\"");
            if !url(src, UrlKind::Image, &mut attrs) {
                // An unusable source keeps the picture's description visible.
                push_escaped_text(tag.attr("alt").unwrap_or_default(), out);
                return;
            }
            attrs.push('"');
            out.push_str("<img");
            out.push_str(&attrs);
            out.push_str(" alt=\"");
            push_escaped(tag.attr("alt").unwrap_or_default(), out);
            out.push('"');
            self.push_attrs(tag, name, out, url);
            out.push('>');
            return;
        }
        if !void && self.open.len() >= MAX_HTML_NESTING {
            return; // Too deep: keep the content, add no level.
        }
        if name == "a" && (in_link || self.has_open_link()) {
            if !tag.self_closing {
                self.open.push((name, false));
            }
            return;
        }
        out.push('<');
        out.push_str(name);
        self.push_attrs(tag, name, out, url);
        out.push('>');
        if !void {
            if tag.self_closing {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            } else {
                self.open.push((name, true));
            }
        }
    }

    fn push_attrs(
        &self,
        tag: &Tag,
        name: &str,
        out: &mut String,
        url: &mut dyn FnMut(&str, UrlKind, &mut String) -> bool,
    ) {
        for (key, value) in &tag.attrs {
            let value = value.trim();
            let keep = match key.as_str() {
                "align" => matches!(
                    value.to_ascii_lowercase().as_str(),
                    "left" | "center" | "right" | "justify"
                ),
                "title" | "lang" => true,
                "scope" => {
                    name == "th"
                        && matches!(
                            value.to_ascii_lowercase().as_str(),
                            "row" | "col" | "rowgroup" | "colgroup"
                        )
                }
                "dir" => matches!(value, "ltr" | "rtl" | "auto"),
                "width" | "height" => name == "img" && is_digits(value, true),
                "colspan" | "rowspan" => matches!(name, "td" | "th") && is_digits(value, false),
                "start" => name == "ol" && is_digits(value, false),
                "value" => name == "li" && is_digits(value, false),
                "type" => name == "ol" && matches!(value, "1" | "a" | "A" | "i" | "I"),
                "open" => name == "details",
                "href" if name == "a" => {
                    let mut vetted = String::new();
                    if url(value, UrlKind::Link, &mut vetted) {
                        out.push_str(" href=\"");
                        out.push_str(&vetted);
                        out.push('"');
                    }
                    false
                }
                _ => false,
            };
            if keep {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                let value = if matches!(key.as_str(), "align" | "scope") {
                    value.to_ascii_lowercase()
                } else {
                    value.to_string()
                };
                push_escaped(&value, out);
                out.push('"');
            }
        }
    }
}

/// Reader-facing text from sanitized HTML. Emit a separate passage at paragraph,
/// list item and table row boundaries; inline formatting joins adjacent words.
/// When extracting an entire block, unsupported raw source stays unindexed.
pub(crate) fn visit_search_text(raw: &str, block: bool, mut visit: impl FnMut(Option<&str>)) {
    let pieces = pieces(raw);
    if block
        && !pieces.iter().any(
            |piece| matches!(piece, Piece::Tag(tag, _) if allowed_element(&tag.name).is_some()),
        )
    {
        return;
    }
    for piece in pieces {
        match piece {
            Piece::Ignorable => {}
            Piece::Text(text) => visit(Some(&decode_entities(text))),
            Piece::Tag(tag, source) => {
                let name = tag.name.as_str();
                if allowed_element(name).is_none() {
                    if !dropped_element(name) {
                        visit(Some(source));
                    }
                    continue;
                }
                match name {
                    "img" if !tag.closing => visit(Some(tag.attr("alt").unwrap_or(""))),
                    "br" | "td" | "th" => visit(Some(" ")),
                    "hr" | "blockquote" | "caption" | "center" | "dd" | "details" | "div"
                    | "dl" | "dt" | "figcaption" | "figure" | "h1" | "h2" | "h3" | "h4" | "h5"
                    | "h6" | "li" | "ol" | "p" | "pre" | "summary" | "table" | "tr" | "ul" => {
                        visit(None);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The text a raw HTML fragment shows: decoded text runs plus the source of
/// tags outside the safe subset, without markup the renderers keep or lower.
pub(crate) fn visible_text(raw: &str) -> Cow<'_, str> {
    if !raw.contains('<') && !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    for piece in pieces(raw) {
        match piece {
            Piece::Ignorable => {}
            Piece::Text(text) => out.push_str(&decode_entities(text)),
            Piece::Tag(tag, source) => {
                if allowed_element(&tag.name).is_none()
                    && inline_role(&tag.name).is_none()
                    && !dropped_element(&tag.name)
                {
                    out.push_str(source);
                }
            }
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn lowered(markdown: &str) -> Vec<Block> {
        lower(&crate::parse_markdown(markdown)).into_owned().blocks
    }

    fn text(value: &str) -> Inline {
        Inline::Text(value.to_string())
    }

    fn within_markup_search_budget<T>(raw: &str, factor: usize, run: impl FnOnce() -> T) -> T {
        MARKUP_SEARCH_BYTES.with(|work| work.set(0));
        let result = run();
        let work = MARKUP_SEARCH_BYTES.with(std::cell::Cell::get);
        assert!(
            work <= factor * raw.len(),
            "terminator searches examined {work} bytes for {} source bytes (budget factor {factor})",
            raw.len()
        );
        result
    }

    #[test]
    fn missing_markup_terminators_have_linear_search_work_in_every_consumer() {
        for opener in ["<?", "<!", "<!--", "<![CDATA[", "<?<!--<![CDATA["] {
            for count in [1, 32, 4096] {
                let raw = opener.repeat(count);
                assert_eq!(
                    within_markup_search_budget(&raw, 4, || visible_text(&raw)),
                    raw
                );
                assert!(
                    within_markup_search_budget(&raw, 4, || url_spans(&raw).collect::<Vec<_>>())
                        .is_empty()
                );
                assert!(
                    within_markup_search_budget(&raw, 4, || {
                        image_references(&raw).collect::<Vec<_>>()
                    })
                    .is_empty()
                );

                let doc = Document {
                    blocks: vec![Block::HtmlBlock(raw.clone())],
                };
                assert_eq!(
                    within_markup_search_budget(&raw, 4, || lower(&doc)).blocks,
                    [Block::Paragraph(vec![text(&raw)])]
                );
                let mut sanitized = String::new();
                within_markup_search_budget(&raw, 4, || {
                    Sanitizer::default().feed(&raw, 0, &mut sanitized, &mut |_, _, _| {
                        panic!("unclosed markup has no URL")
                    });
                });
                let mut escaped = String::new();
                push_escaped_text(&raw, &mut escaped);
                assert_eq!(sanitized, escaped);
            }
        }
    }

    #[test]
    fn exhausted_markup_terminators_do_not_rescan_later_openers() {
        for (complete, opener) in [
            ("<?done?>", "<?"),
            ("<!A>", "<!"),
            ("<!--done-->", "<!--"),
            ("<![CDATA[done]]>", "<![CDATA["),
        ] {
            let tail = opener.repeat(4096);
            let raw = format!("{complete}{tail}");
            assert_eq!(
                within_markup_search_budget(&raw, 5, || visible_text(&raw)),
                tail
            );
            assert!(
                within_markup_search_budget(&raw, 5, || url_spans(&raw).collect::<Vec<_>>())
                    .is_empty()
            );
            assert!(
                within_markup_search_budget(&raw, 5, || {
                    image_references(&raw).collect::<Vec<_>>()
                })
                .is_empty()
            );
        }
    }

    #[test]
    fn bounded_markup_searches_preserve_live_resources_and_original_utf8_spans() {
        let live = "<a href='docs/café.md?x=1&amp;y=2'>next</a>\
                    <img src='images/図.svg' alt='Logo'>";
        // Unclosed comments/CDATA remain literal; complete ones still stop at
        // their first terminator even though the cache records the last one.
        for (open, end) in [("<!--", "-->"), ("<![CDATA[", "]]>")] {
            for closed in [false, true] {
                let prefix = open.repeat(4096);
                let (raw, visible) = if closed {
                    (
                        format!(
                            "é{prefix}<img src='hidden.svg'>{end}{live}\
                             {open}<a href='hidden.md'>hidden</a>{end}"
                        ),
                        "énext".to_owned(),
                    )
                } else {
                    (format!("é{prefix}{live}"), format!("é{prefix}next"))
                };
                assert_eq!(
                    within_markup_search_budget(&raw, 5, || visible_text(&raw)),
                    visible
                );
                let spans =
                    within_markup_search_budget(&raw, 5, || url_spans(&raw).collect::<Vec<_>>());
                assert_eq!(spans.len(), 2);
                for (span, original, destination, kind) in [
                    (
                        &spans[0],
                        "'docs/café.md?x=1&amp;y=2'",
                        "docs/café.md?x=1&y=2",
                        UrlKind::Link,
                    ),
                    (
                        &spans[1],
                        "'images/図.svg'",
                        "images/図.svg",
                        UrlKind::Image,
                    ),
                ] {
                    let start = raw.find(original).unwrap();
                    assert_eq!(span.range, start..start + original.len());
                    assert_eq!(&raw[span.range.clone()], original);
                    assert_eq!(span.destination, destination);
                    assert_eq!(span.kind, kind);
                }
                assert_eq!(
                    within_markup_search_budget(&raw, 5, || {
                        image_references(&raw).collect::<Vec<_>>()
                    }),
                    [("images/図.svg".into(), "Logo".into())]
                );
                let rewritten = within_markup_search_budget(&raw, 5, || {
                    rewrite_urls(&raw, |destination, _| {
                        Ok::<_, ()>(Some(format!("chapter/{destination}")))
                    })
                })
                .unwrap()
                .unwrap();
                assert_eq!(
                    rewritten,
                    raw.replace(
                        "'docs/café.md?x=1&amp;y=2'",
                        "\"chapter/docs/café.md?x=1&amp;y=2\""
                    )
                    .replace("'images/図.svg'", "\"chapter/images/図.svg\"")
                );
            }
        }
    }

    #[test]
    fn ordinary_tags_and_short_comments_need_no_terminator_searches() {
        let raw = "é<!--><!---><b>visible</b><img src='live.svg' alt='Logo'>".repeat(4096);
        assert_eq!(
            within_markup_search_budget(&raw, 0, || visible_text(&raw)),
            "évisible".repeat(4096)
        );
        assert_eq!(
            within_markup_search_budget(&raw, 0, || url_spans(&raw).count()),
            4096
        );
        assert_eq!(
            within_markup_search_budget(&raw, 0, || image_references(&raw).count()),
            4096
        );
    }

    #[test]
    fn destination_rewriting_keeps_link_and_image_roles_and_exact_other_bytes() {
        let raw = "<p data-src='other.svg'><!-- <a href='comment.md'> -->&lt;a href='literal.md'&gt;<span title=\"<a href='title.md'>\">x</span><A HREF = 'next.md?x=1&amp;y=2' href='ignored.md'>next</A><IMG src=next.md alt='image'><iframe src='unsafe.md'></iframe><a href><a href='' href='ignored.md'></p>";
        let mut seen = Vec::new();
        let changed = rewrite_urls(raw, |destination, kind| {
            seen.push((destination.to_owned(), kind));
            let prefix = match kind {
                UrlKind::Link => "chapter/",
                UrlKind::Image => "assets/",
            };
            Ok::<_, ()>(Some(format!("{prefix}{destination}")))
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            seen,
            [
                ("next.md?x=1&y=2".into(), UrlKind::Link),
                ("next.md".into(), UrlKind::Image),
            ]
        );
        assert_eq!(
            changed,
            raw.replace("'next.md?x=1&amp;y=2'", "\"chapter/next.md?x=1&amp;y=2\"")
                .replace("src=next.md", "src=\"assets/next.md\"")
        );
        assert_eq!(rewrite_urls(raw, |_, _| Ok::<_, ()>(None)), Ok(None));
        assert_eq!(
            rewrite_urls(raw, |_, _| Err::<Option<String>, _>("budget")),
            Err("budget")
        );
    }

    #[cfg(feature = "cli")]
    #[test]
    fn image_rebasing_changes_only_real_source_values_and_decodes_entities() {
        let raw = "<p align='center'><!-- <img src='comment.svg'> -->&lt;img src='text.svg'&gt;<span title=\"<img src='title.svg'>\">x</span><IMG alt='中 > logo' SRC = 'logo.svg?x=1&amp;y=2' width=80><img data-src='lazy.svg' src=plain.svg><img src=\"first.svg\" src=\"ignored.svg\"></p>";
        let mut seen = Vec::new();
        let result = rewrite_image_sources(raw, |source| {
            seen.push(source.to_owned());
            Ok::<_, ()>(Some(format!("/chapter/{source}")))
        })
        .unwrap()
        .unwrap();
        assert_eq!(seen, ["logo.svg?x=1&y=2", "plain.svg", "first.svg"]);
        let expected = raw
            .replace(
                "'logo.svg?x=1&amp;y=2'",
                "\"/chapter/logo.svg?x=1&amp;y=2\"",
            )
            .replace("src=plain.svg", "src=\"/chapter/plain.svg\"")
            .replace("src=\"first.svg\"", "src=\"/chapter/first.svg\"");
        assert_eq!(result, expected);
    }

    #[cfg(feature = "cli")]
    #[test]
    fn image_rebasing_preserves_unsupported_and_unchanged_markup() {
        let raw = "<imgish src='a'><img src><img src='' src='ignored'><img alt='none'><!-- <img src='hidden'> --><img src='unterminated";
        assert_eq!(
            rewrite_image_sources(raw, |_| -> Result<Option<String>, ()> {
                panic!("unsupported image markup must not request any file")
            }),
            Ok(None)
        );
        let raw = "<img src='logo.svg'>";
        assert_eq!(
            rewrite_image_sources(raw, |source| Ok::<_, ()>(Some(source.into()))),
            Ok(None)
        );
        assert_eq!(
            rewrite_image_sources(raw, |_| Err::<Option<String>, _>("budget")),
            Err("budget")
        );
    }

    #[test]
    fn documents_without_html_are_borrowed() {
        let doc = crate::parse_markdown("# Plain\n\nNo *markup* here.\n");
        assert!(matches!(lower(&doc), Cow::Borrowed(_)));
    }

    #[test]
    fn comments_vanish_inline_and_as_blocks() {
        assert_eq!(
            lowered("a <!-- hidden --> b\n\n<!-- markdownlint-disable -->\n\nc\n"),
            vec![
                Block::Paragraph(vec![text("a  b")]),
                Block::Paragraph(vec![text("c")]),
            ]
        );
    }

    #[test]
    fn short_comments_end_before_live_markdown_and_trailing_close_text() {
        for comment in ["<!-->", "<!--->"] {
            let source = format!("before {comment} *visible* [next](next.md) --> after");
            assert_eq!(
                lowered(&source),
                vec![Block::Paragraph(vec![
                    text("before  "),
                    Inline::Emphasis(vec![text("visible")]),
                    text(" "),
                    Inline::Link {
                        dest: "next.md".into(),
                        title: None,
                        content: vec![text("next")],
                    },
                    text(" --> after"),
                ])],
                "{comment}"
            );
            assert_eq!(
                sanitized(&source),
                "<p>before  <em>visible</em> <a href=\"next.md\">next</a> --&gt; after</p>",
                "{comment}"
            );
        }
    }

    #[test]
    fn short_comments_preserve_resource_roles_and_original_utf8_ranges() {
        for comment in ["<!-->", "<!--->"] {
            let raw = format!(
                "é{comment}<a href='docs/café.md?x=1&amp;y=2'>next</a>\
                 <img src='images/図.svg' alt='Logo'> --> \
                 <!-- <img src='hidden.svg'><a href='hidden.md'> -->\
                 <img src='malformed.svg' / >"
            );
            let spans: Vec<_> = url_spans(&raw).collect();
            assert_eq!(spans.len(), 2, "{comment}");
            assert_eq!(spans[0].kind, UrlKind::Link);
            assert_eq!(spans[0].destination, "docs/café.md?x=1&y=2");
            assert_eq!(&raw[spans[0].range.clone()], "'docs/café.md?x=1&amp;y=2'");
            assert_eq!(spans[1].kind, UrlKind::Image);
            assert_eq!(spans[1].destination, "images/図.svg");
            assert_eq!(&raw[spans[1].range.clone()], "'images/図.svg'");
            assert_eq!(
                image_references(&raw).collect::<Vec<_>>(),
                [("images/図.svg".into(), "Logo".into())],
                "{comment}"
            );
            let rewritten = rewrite_urls(&raw, |destination, _| {
                Ok::<_, ()>(Some(format!("chapter/{destination}")))
            })
            .unwrap()
            .unwrap();
            assert_eq!(
                rewritten,
                raw.replace(
                    "'docs/café.md?x=1&amp;y=2'",
                    "\"chapter/docs/café.md?x=1&amp;y=2\""
                )
                .replace("'images/図.svg'", "\"chapter/images/図.svg\""),
                "{comment}"
            );
            assert_eq!(visible_text(&raw), "énext --> <img src='malformed.svg' / >");
        }
    }

    #[test]
    fn processing_instructions_keep_internal_tags_and_urls_opaque() {
        let source = "before <?pi hidden > <img src='hidden.svg' alt='hidden'> ?> after";
        assert_eq!(
            lowered(source),
            [Block::Paragraph(vec![text("before  after")])]
        );
        assert_eq!(sanitized(source), "<p>before  after</p>");

        let raw = "é<?pi hidden > <a href='hidden.md'>hidden</a><img src='hidden.svg'> ?>\
                   <a href='docs/café.md?x=1&amp;y=2'>next</a>\
                   <img src='images/図.svg' alt='Logo'>";
        let spans: Vec<_> = url_spans(raw).collect();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].kind, UrlKind::Link);
        assert_eq!(spans[0].destination, "docs/café.md?x=1&y=2");
        assert_eq!(&raw[spans[0].range.clone()], "'docs/café.md?x=1&amp;y=2'");
        assert_eq!(spans[1].kind, UrlKind::Image);
        assert_eq!(spans[1].destination, "images/図.svg");
        assert_eq!(&raw[spans[1].range.clone()], "'images/図.svg'");
        assert_eq!(
            image_references(raw).collect::<Vec<_>>(),
            [("images/図.svg".into(), "Logo".into())]
        );
        let mut seen = Vec::new();
        let rewritten = rewrite_urls(raw, |destination, kind| {
            seen.push((destination.to_owned(), kind));
            Ok::<_, ()>(Some(format!("chapter/{destination}")))
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            seen,
            [
                ("docs/café.md?x=1&y=2".into(), UrlKind::Link),
                ("images/図.svg".into(), UrlKind::Image)
            ]
        );
        assert_eq!(
            rewritten,
            raw.replace(
                "'docs/café.md?x=1&amp;y=2'",
                "\"chapter/docs/café.md?x=1&amp;y=2\""
            )
            .replace("'images/図.svg'", "\"chapter/images/図.svg\"")
        );
        assert_eq!(visible_text(raw), "énext");
    }

    #[test]
    fn declarations_and_incomplete_instructions_keep_existing_boundaries() {
        for prefix in ["<!A hidden >", "<?pi hidden >", "<?>"] {
            let raw = format!("é{prefix}visible<img src='live.svg' alt='Logo'>");
            assert_eq!(visible_text(&raw), "évisible", "{prefix}");
            let spans: Vec<_> = url_spans(&raw).collect();
            assert_eq!(spans.len(), 1, "{prefix}");
            assert_eq!(spans[0].kind, UrlKind::Image);
            assert_eq!(&raw[spans[0].range.clone()], "'live.svg'");
            assert_eq!(
                image_references(&raw).collect::<Vec<_>>(),
                [("live.svg".into(), "Logo".into())],
                "{prefix}"
            );
        }

        // Many unmatched openers exercise all three tokenizer walks without
        // changing their longstanding first-'>' fallback behavior.
        let raw = format!(
            "{}<img src='tail.svg' alt='Tail'>",
            "<?incomplete>visible ".repeat(4096)
        );
        assert_eq!(visible_text(&raw), "visible ".repeat(4096));
        let spans: Vec<_> = url_spans(&raw).collect();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].destination, "tail.svg");
        assert_eq!(&raw[spans[0].range.clone()], "'tail.svg'");
        assert_eq!(
            image_references(&raw).collect::<Vec<_>>(),
            [("tail.svg".into(), "Tail".into())]
        );
    }

    #[test]
    fn ignorable_markup_keeps_native_pdf_and_svg_content_in_direct_ast_inputs() {
        // Direct AST consumers do not run the Markdown scanner. Verify both
        // node forms reach the renderers' shared safe lowering unchanged.
        let expected = Document {
            blocks: vec![Block::Paragraph(vec![
                text("before "),
                Inline::Strong(vec![text("visible")]),
                text(" --> after"),
            ])],
        };
        let pdf_options = crate::PdfOptions::default();
        let expected_pdf = crate::render_pdf_document(&expected, &pdf_options).unwrap();
        let svg_options = crate::svg::SvgOptions::default();
        let expected_svg = crate::svg::render_svg_with_report(&expected, &svg_options);
        assert!(expected_svg.1.glyphs_drawn > 0);
        for comment in ["<!-->", "<!--->", "<?pi hidden > <img src='hidden.svg'> ?>"] {
            for block in [
                Block::HtmlBlock(format!("<p>before {comment}<b>visible</b> --> after</p>")),
                Block::Paragraph(vec![
                    text("before "),
                    Inline::Html(comment.into()),
                    Inline::Strong(vec![text("visible")]),
                    text(" --> after"),
                ]),
            ] {
                let document = Document {
                    blocks: vec![block],
                };
                assert_eq!(lower(&document).as_ref(), &expected, "{comment}");
                assert_eq!(
                    crate::render_pdf_document(&document, &pdf_options).unwrap(),
                    expected_pdf,
                    "{comment}"
                );
                assert_eq!(
                    crate::svg::render_svg_with_report(&document, &svg_options),
                    expected_svg,
                    "{comment}"
                );
            }
        }
    }

    #[test]
    fn inline_formatting_tags_become_native_nodes() {
        assert_eq!(
            lowered("x <b>bold</b> <i>it</i> <kbd>Ctrl</kbd> <del>gone</del><br>y\n"),
            vec![Block::Paragraph(vec![
                text("x "),
                Inline::Strong(vec![text("bold")]),
                text(" "),
                Inline::Emphasis(vec![text("it")]),
                text(" "),
                Inline::Code("Ctrl".to_string()),
                text(" "),
                Inline::Strikethrough(vec![text("gone")]),
                Inline::HardBreak,
                text("y"),
            ])]
        );
    }

    #[test]
    fn anchors_and_images_keep_only_safe_attributes() {
        assert_eq!(
            lowered(
                "<a href=\"https://e.x/a?b=1&amp;c=2\" onclick=\"evil()\">go</a> \
                 <img src=\"logo.png\" alt=\"Logo\" width=\"100\" onerror=\"x()\">\n"
            ),
            vec![Block::Paragraph(vec![
                Inline::Link {
                    dest: "https://e.x/a?b=1&c=2".to_string(),
                    title: None,
                    content: vec![text("go")],
                },
                text(" "),
                Inline::Image {
                    dest: "logo.png".to_string(),
                    title: None,
                    alt: "Logo".to_string(),
                },
            ])]
        );
    }

    #[test]
    fn unsafe_and_unknown_tags_stay_raw_for_escaping() {
        let blocks = lowered("A <script>alert(1)</script> b\n");
        assert_eq!(
            blocks,
            vec![Block::Paragraph(vec![
                text("A "),
                Inline::Html("<script>".to_string()),
                text("alert(1)"),
                Inline::Html("</script>".to_string()),
                text(" b"),
            ])]
        );
    }

    #[test]
    fn centered_readme_header_lowers_to_heading_image_and_text() {
        let blocks = lowered(
            "<div align=\"center\">\n\n# Title\n\n<img src=\"logo.png\" alt=\"Logo\">\n\n</div>\n\n\
             <p align=\"center\">\n  <img src=\"a.png\" width=\"40\">\n  <br>Made with &hearts;\n</p>\n",
        );
        assert_eq!(
            blocks,
            vec![
                Block::Heading {
                    level: 1,
                    inlines: vec![text("Title")],
                },
                Block::Paragraph(vec![Inline::Image {
                    dest: "logo.png".to_string(),
                    title: None,
                    alt: "Logo".to_string(),
                }]),
                Block::Paragraph(vec![
                    Inline::Image {
                        dest: "a.png".to_string(),
                        title: None,
                        alt: String::new(),
                    },
                    text(" "),
                    Inline::HardBreak,
                    text("Made with \u{2665}"),
                ]),
            ]
        );
    }

    #[test]
    fn details_summary_headings_pre_and_rules() {
        let blocks = lowered(
            "<details>\n<summary>More &amp; less</summary>\n\nHidden\n\n</details>\n\n\
             <h2>Sub <em>title</em></h2>\n<hr>\n<pre>\nfn main() {\n  1 &lt; 2\n}\n</pre>\n",
        );
        assert_eq!(
            blocks,
            vec![
                Block::Paragraph(vec![Inline::Strong(vec![text("More & less")])]),
                Block::Paragraph(vec![text("Hidden")]),
                Block::Heading {
                    level: 2,
                    inlines: vec![text("Sub "), Inline::Emphasis(vec![text("title")])],
                },
                Block::ThematicBreak,
                Block::CodeBlock {
                    lang: None,
                    code: "fn main() {\n  1 < 2\n}\n".to_string(),
                },
            ]
        );
    }

    #[test]
    fn html_lists_quotes_and_tables_become_markdown_structures() {
        let blocks = lowered(
            "<ul>\n<li>one</li>\n<li><b>two</b></li>\n</ul>\n\n\
             <blockquote>quoted</blockquote>\n\n\
             <table>\n<tr><th>A</th><th>B</th></tr>\n<tr><td>1</td><td><a href=\"#x\">2</a></td></tr>\n</table>\n",
        );
        assert_eq!(
            blocks,
            vec![
                Block::List(List {
                    ordered: false,
                    start: 1,
                    tight: true,
                    items: vec![
                        ListItem {
                            task: None,
                            blocks: vec![Block::Paragraph(vec![text("one")])],
                        },
                        ListItem {
                            task: None,
                            blocks: vec![Block::Paragraph(vec![Inline::Strong(vec![text("two")])])],
                        },
                    ],
                }),
                Block::BlockQuote(vec![Block::Paragraph(vec![text("quoted")])]),
                Block::Table(Table {
                    col_spans: Vec::new(),
                    row_spans: Vec::new(),
                    align: vec![Align::None, Align::None],
                    head: vec![vec![text("A")], vec![text("B")]],
                    rows: vec![vec![
                        vec![text("1")],
                        vec![Inline::Link {
                            dest: "#x".to_string(),
                            title: None,
                            content: vec![text("2")],
                        }],
                    ]],
                }),
            ]
        );
    }

    #[test]
    fn unclosed_and_stray_tags_never_lose_text() {
        assert_eq!(
            lowered("<b>open and </i>stray\n"),
            vec![Block::Paragraph(vec![Inline::Strong(vec![text(
                "open and stray"
            )])])]
        );
        assert_eq!(
            lowered("a < b and c<d\n"),
            vec![Block::Paragraph(vec![text("a < b and c<d")])]
        );
    }

    #[test]
    fn adversarial_tag_floods_stay_shallow() {
        fn depth(inlines: &[Inline]) -> usize {
            inlines
                .iter()
                .map(|inline| match inline {
                    Inline::Strong(children) | Inline::Emphasis(children) => 1 + depth(children),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        fn block_depth(blocks: &[Block]) -> usize {
            blocks
                .iter()
                .map(|block| match block {
                    Block::BlockQuote(inner) => 1 + block_depth(inner),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        let flood = format!("x {}deep{}\n", "<b>".repeat(10_000), "</b>".repeat(10_000));
        let blocks = lowered(&flood);
        let [Block::Paragraph(inlines)] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        assert!(depth(inlines) <= MAX_HTML_NESTING);
        let quotes = format!(
            "<div>{}q{}</div>\n",
            "<blockquote>".repeat(5_000),
            "</blockquote>".repeat(5_000)
        );
        assert!(block_depth(&lowered(&quotes)) <= MAX_HTML_NESTING);
        // Rendering the flood must not overflow the stack either.
        let html = crate::render_html(&flood, &crate::HtmlOptions::default()).unwrap();
        assert!(html.contains("deep"));
    }

    #[test]
    fn pseudo_random_html_never_panics_and_lowers_idempotently() {
        const FRAGMENTS: &[&str] = &[
            "<b>",
            "</b>",
            "<i>",
            "</em>",
            "<a href=\"x\">",
            "</a>",
            "<img src=\"p.png\" alt='a'>",
            "<br>",
            "<br/>",
            "<p align=center>",
            "</p>",
            "<div>",
            "</div>",
            "<ul>",
            "<li>",
            "</ul>",
            "<ol start=3>",
            "</ol>",
            "<table>",
            "<tr>",
            "<td>",
            "<th>",
            "</td>",
            "</table>",
            "<pre>",
            "</pre>",
            "<blockquote>",
            "</blockquote>",
            "<h2>",
            "</h2>",
            "<details>",
            "<summary>",
            "</summary>",
            "<!-- c -->",
            "<!--",
            "-->",
            "<?x?>",
            "<!DOCTYPE html>",
            "<script>",
            "</script>",
            "<",
            ">",
            "&amp;",
            "&#x1F600;",
            "&#0;",
            "&bogus;",
            "&",
            "\"",
            "'",
            "=",
            "text",
            " ",
            "\n",
            "\n\n",
            "*em*",
            "`code`",
            "# h",
            "- item",
            "> q",
            "| a |\n|---|\n| b |",
            "\u{e9}",
            "\u{4e2d}",
            "<kbd>",
            "</kbd>",
            "<span title=\"<b>\">",
            "</span>",
            "<a\nb>",
        ];
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..400 {
            let len = (next() % 40) as usize;
            let source: String = (0..len)
                .map(|_| FRAGMENTS[(next() % FRAGMENTS.len() as u64) as usize])
                .collect();
            let doc = crate::parse_markdown(&source);
            let once = lower(&doc).into_owned();
            assert_eq!(lower(&once).into_owned(), once, "{source:?}");
            let html = crate::render_html_document(&doc, &crate::HtmlOptions::default()).unwrap();
            assert!(!html.contains("<script"), "{source:?}");
            crate::render_pdf_document(&doc, &crate::PdfOptions::default()).unwrap();
        }
    }

    fn sanitized(markdown: &str) -> String {
        let html = crate::render_html(markdown, &crate::HtmlOptions::default()).unwrap();
        let start = html.find("<main class=\"fmd\">").unwrap() + "<main class=\"fmd\">".len();
        let end = html.rfind("</main>").unwrap();
        html[start..end].trim().to_string()
    }

    #[test]
    fn sanitizer_keeps_github_layout_markup() {
        assert_eq!(
            sanitized(
                "<p align=\"CENTER\" class=\"x\" id=\"y\">\n<img src=\"logo.png\" width=\"120\" height=\"50%\" onerror=\"x()\">\n</p>\n"
            ),
            "<p align=\"center\">\n<img src=\"logo.png\" alt=\"\" width=\"120\" height=\"50%\">\n</p>"
        );
        assert_eq!(
            sanitized("<details open>\n<summary>More</summary>\n\nBody *md*\n\n</details>\n"),
            "<details open=\"\">\n<summary>More</summary>\n<p>Body <em>md</em></p>\n</details>"
        );
        assert_eq!(
            sanitized("Press <kbd>Ctrl</kbd>+<kbd>C</kbd>, H<sub>2</sub>O, x<sup>2</sup>.\n"),
            "<p>Press <kbd>Ctrl</kbd>+<kbd>C</kbd>, H<sub>2</sub>O, x<sup>2</sup>.</p>"
        );
    }

    #[test]
    fn sanitizer_blocks_script_urls_handlers_and_injection() {
        for markdown in [
            "<a href=\"javascript:alert(1)\">x</a>\n",
            "<a href=\"&#x6A;avascript:alert(1)\">x</a>\n",
            "<a href=\"java\tscript:alert(1)\">x</a>\n",
            "<img src=\"javascript:alert(1)\" alt=\"pic\">\n",
            "<div onclick=\"alert(1)\" style=\"background:url(javascript:alert(1))\">x</div>\n",
            "<svg onload=\"alert(1)\"><script>alert(1)</script></svg>\n",
            "<a title='\"><script>alert(1)</script>'>x</a>\n",
            "<iframe src=\"https://evil.example\"></iframe>\n",
        ] {
            let out = sanitized(markdown);
            let lower = out.to_ascii_lowercase();
            assert!(!lower.contains("javascript:"), "{markdown:?} -> {out}");
            assert!(!lower.contains("<script"), "{markdown:?} -> {out}");
            assert!(!lower.contains("<svg"), "{markdown:?} -> {out}");
            assert!(!lower.contains("<iframe"), "{markdown:?} -> {out}");
            // Handlers and styles never survive as live attributes; escaped,
            // inert source text (`&lt;div onclick=...`) is not markup.
            for live_tag in lower
                .split('<')
                .skip(1)
                .filter_map(|rest| rest.split_once('>'))
            {
                for attr in [" onclick", " onload", " onerror", " style"] {
                    assert!(!live_tag.0.contains(attr), "{markdown:?} -> {out}");
                }
            }
        }
        // A title can carry quotes, but only escaped inside the attribute.
        assert_eq!(
            sanitized("<a title='\"><b>'>x</a>\n"),
            "<p><a title=\"&quot;&gt;&lt;b&gt;\">x</a></p>"
        );
    }

    #[test]
    fn stray_closers_cannot_end_renderer_markup_and_open_tags_close() {
        // A raw `</div>` inside a table cell must not close the table wrapper,
        // and `</main>`/`</body>` are escaped text.
        let out = sanitized("| a |\n|---|\n| x </div></td></table></main> y |\n");
        assert!(
            out.contains("<td>x  y</td>") || out.contains("<td>x &lt;/main&gt; y</td>"),
            "{out}"
        );
        assert_eq!(
            out.matches("<div").count(),
            out.matches("</div>").count(),
            "{out}"
        );
        // Unclosed inline tags close with their paragraph; block ones with
        // their container.
        assert_eq!(
            sanitized("a <b>bold\n\nnext\n"),
            "<p>a <b>bold</b></p>\n<p>next</p>"
        );
        let quoted = sanitized("> <div align=\"right\">\n>\n> quoted\n\noutside\n");
        assert!(quoted.contains("</div></blockquote>"), "{quoted}");
        assert!(quoted.ends_with("<p>outside</p>"), "{quoted}");
    }

    #[test]
    fn local_raw_images_embed_like_markdown_images() {
        let png = [137, 80, 78, 71, 13, 10, 26, 10];
        let opts = crate::HtmlOptions {
            image_assets: vec![crate::PdfImageAsset::new("pic.png", png.to_vec())],
            ..crate::HtmlOptions::default()
        };
        let html = crate::render_html("<img src=\"pic.png\" width=\"10\">\n", &opts).unwrap();
        let markdown = crate::render_html("![](pic.png)\n", &opts).unwrap();
        let data_uri = |html: &str| {
            let start = html.find("src=\"").unwrap() + 5;
            html[start..start + html[start..].find('"').unwrap()].to_string()
        };
        assert_eq!(data_uri(&html), data_uri(&markdown));
    }

    #[test]
    fn digit_sup_and_sub_become_script_digits_and_others_stay_plain() {
        assert_eq!(
            lowered("x<sup>2</sup>, H<sub>2</sub>O, 10<sup>-3</sup>, a<sub>i</sub>\n"),
            vec![Block::Paragraph(vec![text(
                "x\u{B2}, H\u{2082}O, 10-3, ai"
            )])]
        );
    }

    #[test]
    fn lowering_is_idempotent() {
        let doc = crate::parse_markdown(
            "<p>x <b>y</b> <script>z</script></p>\n\n<!-- c -->\n\nq <span>r</span>\n",
        );
        let once = lower(&doc).into_owned();
        let twice = lower(&once).into_owned();
        assert_eq!(once, twice);
    }

    #[test]
    fn entities_decode_named_and_numeric_references() {
        assert_eq!(
            decode_entities("&lt;&#65;&#x42;&copy;&bogus; &"),
            "<AB\u{a9}&bogus; &"
        );
    }
}
