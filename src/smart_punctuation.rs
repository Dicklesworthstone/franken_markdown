//! Opt-in typographic punctuation ("smart punctuation") as an AST transform.
//!
//! [`smarten_punctuation`] rewrites the text of a parsed [`Document`]:
//! straight double and single quotes become curly quotes, an apostrophe
//! inside or after a word becomes `’`, `--` becomes an en dash, `---` an em
//! dash and `...` an ellipsis. It never touches code spans, code blocks,
//! math, raw HTML text, link titles or image alt text, and it leaves URLs
//! and email addresses written in the text (autolinks included) exactly as
//! typed. External, image and unresolved destinations stay byte-exact. A
//! resolved local fragment is remapped only when necessary to keep addressing
//! the same source heading, footnote or citation after its generated identifier
//! changes. This includes supported raw HTML `href` attributes; other markup
//! stays unchanged.
//!
//! Every renderer reads the same transformed document, so HTML, PDF, EPUB
//! and SVG agree. Quote direction is decided over each paragraph, heading,
//! table cell or definition as one stream of characters, so a quote next to
//! emphasis, a link or a code span sees its real neighbours: `"*word*"`
//! becomes `“*word*”`. Code spans, math and images count as word characters
//! (so `` `Vec`'s `` takes an apostrophe); line breaks, including a raw
//! `<br>`, count as spaces.
//!
//! Transforming `--` or `---` in a heading can change its id, because a
//! slug keeps `-` as a word separator but drops `–` and `—`. Links inside
//! the document keep addressing their original targets, including when a
//! changed heading renumbers another heading or a reserved note identifier;
//! links from outside the document see the new ids.
//!
//! For source Markdown use [`crate::parse::parse_with_smart_punctuation`] to
//! retain straight punctuation written with escapes or character references.
//! The AST-only transform has no access to the original spelling. Runs of
//! four or more hyphens or dots are left alone, as are quotes with space on
//! both sides. Leading elisions are recognized only for `'tis`, `'twas`,
//! `'til`, `'em`, `'n'` and `'cause`; any other quote at the start of a word
//! opens.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{Block, DefinitionItem, Document, Inline};

/// Apply typographic punctuation to every prose run of `doc`; see the module
/// documentation for exactly what changes. Idempotent.
pub fn smarten_punctuation(doc: &mut Document) {
    transform(doc, &BTreeMap::new());
}

pub(crate) fn is_smart_mark(ch: char) -> bool {
    matches!(ch, '\'' | '"' | '-' | '.')
}

/// The source parser replaces U+0000 (including numeric references to zero)
/// with U+FFFD before producing any text. Its opt-in tokenizer can therefore
/// prefix a protected mark with NUL without colliding with authored content.
/// Consume those private markers before looking up anchors or exposing the AST.
/// Each recorded index addresses the flattened character stream of one inline run.
pub(crate) fn finish_source_punctuation(doc: &mut Document, may_have_markers: bool) {
    let protected = remove_source_markers(doc.blocks.iter_mut(), may_have_markers);
    transform(doc, &protected);
}

/// Consume private text markers without moving or editing destination strings:
/// parser-owned navigation keys must remain valid until the book captures them.
pub(crate) fn prepare_spanned_source_punctuation(
    doc: &mut crate::SpannedDocument,
    may_have_markers: bool,
) -> BTreeMap<usize, Vec<usize>> {
    remove_source_markers(
        doc.blocks.iter_mut().map(|block| &mut block.node),
        may_have_markers,
    )
}

pub(crate) fn finish_prepared_source_punctuation(
    doc: &mut Document,
    protected: &BTreeMap<usize, Vec<usize>>,
) {
    transform(doc, protected);
}

fn remove_source_markers<'a>(
    blocks: impl Iterator<Item = &'a mut Block>,
    may_have_markers: bool,
) -> BTreeMap<usize, Vec<usize>> {
    let mut protected = BTreeMap::new();
    if !may_have_markers {
        return protected;
    }
    let mut run = 0;
    let mut remove = |inlines: &mut [Inline]| {
        let mut pieces = Vec::new();
        collect(inlines, &mut pieces);
        let mut index = 0;
        for piece in pieces {
            match piece {
                Piece::Text(text) if text.contains('\0') => {
                    text.retain(|ch| {
                        if ch == '\0' {
                            protected.entry(run).or_insert_with(Vec::new).push(index);
                            false
                        } else {
                            index += 1;
                            true
                        }
                    });
                }
                Piece::Text(text) => index += text.chars().count(),
                Piece::Image(alt) => {
                    alt.retain(|ch| ch != '\0');
                    index += 1;
                }
                Piece::Context(_) => index += 1,
            }
        }
        run += 1;
    };
    for block in blocks {
        visit_runs(std::slice::from_mut(block), &mut remove);
    }
    protected
}

fn transform(doc: &mut Document, protected: &BTreeMap<usize, Vec<usize>>) {
    // Ordinary prose needs no anchor inventory. Only transformed heading text
    // can change heading IDs, collision suffixes or reserved note identifiers.
    let original = headings_need_work(&doc.blocks).then(|| crate::html::heading_identifiers(doc));
    let mut run = 0;
    visit_runs(&mut doc.blocks, &mut |inlines| {
        smarten_inlines(
            inlines,
            protected.get(&run).map(Vec::as_slice).unwrap_or_default(),
        );
        run += 1;
    });
    if let Some(original) = original {
        preserve_local_navigation(doc, original);
    }
}

fn headings_need_work(blocks: &[Block]) -> bool {
    fn inlines_need_work(inlines: &[Inline]) -> bool {
        inlines.iter().any(|inline| match inline {
            Inline::Text(text) => needs_work(text),
            Inline::Emphasis(children)
            | Inline::Strong(children)
            | Inline::Strikethrough(children)
            | Inline::Link {
                content: children, ..
            } => inlines_need_work(children),
            _ => false,
        })
    }

    blocks.iter().any(|block| match block {
        Block::Heading { inlines, .. } => inlines_need_work(inlines),
        Block::BlockQuote(children)
        | Block::FootnoteDefinition {
            blocks: children, ..
        } => headings_need_work(children),
        Block::List(list) => list
            .items
            .iter()
            .any(|item| headings_need_work(&item.blocks)),
        _ => false,
    })
}

/// Bind navigation before any transformed title can claim another heading's
/// old spelling. Source-order slots include omitted note headings; matching
/// visible text or zipping publication order would lose that ownership.
fn preserve_local_navigation(doc: &mut Document, original: crate::html::HeadingIdentifiers) {
    let current = crate::html::heading_identifiers(doc);
    let remap = NavigationRemap::new(original, current);
    crate::safe_html::visit_destinations(&mut doc.blocks, &mut |destination, kind| {
        if kind == crate::safe_html::UrlKind::Link
            && destination
                .trim_matches(|ch: char| ch.is_ascii_whitespace() || ch.is_control())
                .starts_with(['#', '?'])
            && let Some(rebound) = remap.destination(destination)
        {
            *destination = rebound;
        }
    });
}

/// Source-owned target identity, shared by local and cross-chapter navigation.
pub(crate) struct NavigationRemap {
    original_aliases: crate::anchors::HeadingAliases,
    current_aliases: crate::anchors::HeadingAliases,
    targets: BTreeMap<String, String>,
    current_exact: BTreeSet<String>,
}

impl NavigationRemap {
    pub(crate) fn new(
        original: crate::html::HeadingIdentifiers,
        current: crate::html::HeadingIdentifiers,
    ) -> Self {
        let mut targets: BTreeMap<String, String> = original
            .headings
            .iter()
            .zip(&current.headings)
            .filter_map(|(old, new)| Some((old.as_ref()?.clone(), new.as_ref()?.clone())))
            .collect();
        let current_notes: BTreeMap<_, _> = current
            .footnotes
            .iter()
            .map(|note| (note.source_id.as_str(), note))
            .collect();
        for old in &original.footnotes {
            if let Some(new) = current_notes.get(old.source_id.as_str()) {
                targets.insert(old.body.clone(), new.body.clone());
                targets.insert(old.reference.clone(), new.reference.clone());
            }
        }
        let current_exact: BTreeSet<_> = current
            .headings
            .iter()
            .flatten()
            .chain(&current.other_anchors)
            .cloned()
            .collect();
        Self {
            original_aliases: original.aliases,
            current_aliases: current.aliases,
            targets,
            current_exact,
        }
    }

    /// Return a replacement only when the authored fragment would lose its
    /// original target. Queries and still-valid encoded spellings are retained.
    pub(crate) fn destination(&self, destination: &str) -> Option<String> {
        // Safe HTML URLs may carry surrounding whitespace or controls. Match
        // the renderer's URL interpretation without rewriting a valid literal.
        let destination =
            destination.trim_matches(|ch: char| ch.is_ascii_whitespace() || ch.is_control());
        let (prefix, fragment) = destination.split_once('#')?;
        let decoded = crate::anchors::decode_fragment(fragment)?;
        let target = self
            .targets
            .get(decoded.as_str())
            .map(String::as_str)
            .or_else(|| {
                self.original_aliases
                    .resolve_alias(&decoded)
                    .and_then(|id| self.targets.get(id).map(String::as_str))
            })?;
        let still_resolves = self
            .current_exact
            .get(decoded.as_str())
            .map(String::as_str)
            .or_else(|| self.current_aliases.resolve_alias(&decoded));
        if still_resolves == Some(target) {
            // Preserve the author's query and encoded spelling whenever it
            // still reaches the original source-owned target.
            return None;
        }
        let mut rebound = format!("{prefix}#");
        push_fragment_identifier(target, &mut rebound);
        Some(rebound)
    }
}

/// A generated identifier is literal text, not an already escaped URL. A
/// percent sign in a source note ID must therefore be encoded, not decoded a
/// second time; unreserved bytes also exclude URL/HTML delimiters.
fn push_fragment_identifier(id: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

fn visit_runs(blocks: &mut [Block], visit: &mut impl FnMut(&mut [Inline])) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph(inlines) => visit(inlines),
            Block::BlockQuote(children)
            | Block::FootnoteDefinition {
                blocks: children, ..
            } => {
                visit_runs(children, visit);
            }
            Block::List(list) => {
                for item in &mut list.items {
                    visit_runs(&mut item.blocks, visit);
                }
            }
            Block::Table(table) => {
                for cell in table.head.iter_mut().chain(table.rows.iter_mut().flatten()) {
                    visit(cell);
                }
            }
            Block::DefinitionList(items) => {
                for DefinitionItem { terms, definitions } in items {
                    for run in terms.iter_mut().chain(definitions.iter_mut()) {
                        visit(run);
                    }
                }
            }
            Block::CodeBlock { .. }
            | Block::ThematicBreak
            | Block::HtmlBlock(_)
            | Block::MathBlock(_)
            | Block::PageBreak => {}
        }
    }
}

/// One element of a container's character stream: an editable text node, or
/// an opaque inline that only supplies context for its neighbours.
enum Piece<'a> {
    Text(&'a mut String),
    Image(&'a mut String),
    Context(char),
}

/// Stand-in for an opaque inline that reads like a word (code, math, image).
const WORD: char = 'x';

fn collect<'a>(inlines: &'a mut [Inline], out: &mut Vec<Piece<'a>>) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => out.push(Piece::Text(text)),
            Inline::Emphasis(children)
            | Inline::Strong(children)
            | Inline::Strikethrough(children) => {
                collect(children, out);
            }
            Inline::Link { content, .. } => collect(content, out),
            Inline::Code(_) | Inline::Math(_) | Inline::FootnoteRef { .. } => {
                out.push(Piece::Context(WORD));
            }
            Inline::Image { alt, .. } => out.push(Piece::Image(alt)),
            Inline::SoftBreak | Inline::HardBreak | Inline::DisplayMath(_) => {
                out.push(Piece::Context(' '));
            }
            Inline::Html(raw) if is_line_break_tag(raw) => out.push(Piece::Context(' ')),
            // Other raw HTML is transparent: a tag between a word and its
            // quote must not change the quote's direction.
            Inline::Html(_) => {}
        }
    }
}

/// `<br>`, `<br/>` or `<br ...>` in any letter case.
fn is_line_break_tag(raw: &str) -> bool {
    let bytes = raw.trim().as_bytes();
    bytes.len() >= 4
        && bytes[0] == b'<'
        && bytes[1..3].eq_ignore_ascii_case(b"br")
        && matches!(bytes[3], b'>' | b'/' | b' ' | b'\t' | b'\n')
}

/// What to do with one character of the stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Keep,
    Replace(char),
    Drop,
}

fn smarten_inlines(inlines: &mut [Inline], literal: &[usize]) {
    let mut pieces = Vec::new();
    collect(inlines, &mut pieces);
    if !pieces
        .iter()
        .any(|piece| matches!(piece, Piece::Text(text) if needs_work(text)))
    {
        return;
    }
    // The flattened stream, and for each character the text piece it came
    // from (None for context stand-ins).
    let mut chars = Vec::new();
    let mut owner = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Text(text) => {
                for ch in text.chars() {
                    chars.push(ch);
                    owner.push(Some(index));
                }
            }
            Piece::Context(_) | Piece::Image(_) => {
                chars.push(match piece {
                    Piece::Context(ch) => *ch,
                    _ => WORD,
                });
                owner.push(None);
            }
        }
    }
    let mut literal_flags = vec![false; chars.len()];
    for &index in literal {
        if let Some(slot) = literal_flags.get_mut(index) {
            *slot = true;
        }
    }
    let actions = plan(&chars, &owner, &literal_flags);
    let mut cursor = 0;
    for piece in &mut pieces {
        match piece {
            Piece::Text(text) => {
                let len = text.chars().count();
                let span = &actions[cursor..cursor + len];
                if span.iter().any(|action| *action != Action::Keep) {
                    let mut rebuilt = String::with_capacity(text.len() + 2 * len);
                    for (ch, action) in text.chars().zip(span) {
                        match action {
                            Action::Keep => rebuilt.push(ch),
                            Action::Replace(new) => rebuilt.push(*new),
                            Action::Drop => {}
                        }
                    }
                    **text = rebuilt;
                }
                cursor += len;
            }
            Piece::Context(_) | Piece::Image(_) => cursor += 1,
        }
    }
}

fn needs_work(text: &str) -> bool {
    text.contains(['"', '\'']) || text.contains("--") || text.contains("...")
}

/// Mark the characters of every URL or email address in the stream, so the
/// transform leaves them exactly as written. A token is a run without
/// whitespace; its address part excludes surrounding brackets, quotes and
/// trailing sentence punctuation, which are still smartened.
fn addresses(chars: &[char]) -> Vec<bool> {
    let mut protected = vec![false; chars.len()];
    let mut start = 0;
    while start < chars.len() {
        if chars[start].is_whitespace() {
            start += 1;
            continue;
        }
        let end = start
            + chars[start..]
                .iter()
                .take_while(|ch| !ch.is_whitespace())
                .count();
        let mut first = start;
        while first < end
            && matches!(
                chars[first],
                '"' | '\'' | '(' | '[' | '{' | '<' | '\u{201C}' | '\u{2018}'
            )
        {
            first += 1;
        }
        let mut last = end;
        while last > first
            && matches!(
                chars[last - 1],
                '"' | '\''
                    | '.'
                    | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | ')'
                    | ']'
                    | '}'
                    | '>'
                    | '\u{201D}'
                    | '\u{2019}'
            )
        {
            last -= 1;
        }
        if is_address(&chars[first..last]) {
            protected[first..last].fill(true);
        }
        start = end;
    }
    protected
}

fn is_address(token: &[char]) -> bool {
    let text: String = token.iter().collect();
    if text.contains("://") || text.to_ascii_lowercase().starts_with("www.") {
        return true;
    }
    // local@domain.tld
    text.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && domain
                .split_once('.')
                .is_some_and(|(name, tld)| !name.is_empty() && !tld.is_empty())
    })
}

/// Decide every character's action. Multi-character sequences (dashes,
/// ellipses) are replaced only when they lie inside one text piece and none of
/// their characters came from an escape or character reference.
fn plan(chars: &[char], owner: &[Option<usize>], literal: &[bool]) -> Vec<Action> {
    let protected = addresses(chars);
    let mut actions = vec![Action::Keep; chars.len()];
    let mut i = 0;
    while i < chars.len() {
        if owner[i].is_none() || protected[i] {
            i += 1;
            continue;
        }
        let ch = chars[i];
        match ch {
            '-' | '.' => {
                // Consume the whole contiguous run in this text piece so
                // "----", "....", "\---", "--\-" and "a\....b" stay literal
                // rather than partly converting an unescaped suffix or prefix.
                let len = chars[i..]
                    .iter()
                    .zip(&owner[i..])
                    .zip(&protected[i..])
                    .take_while(|((c, o), p)| **c == ch && **o == owner[i] && !**p)
                    .count();
                if !literal[i..i + len].iter().any(|&escaped| escaped) {
                    let replacement = match (ch, len) {
                        ('-', 2) => Some('\u{2013}'),
                        ('-', 3) => Some('\u{2014}'),
                        ('.', 3) => Some('\u{2026}'),
                        _ => None,
                    };
                    if let Some(new) = replacement {
                        actions[i] = Action::Replace(new);
                        for action in &mut actions[i + 1..i + len] {
                            *action = Action::Drop;
                        }
                    }
                }
                i += len;
                continue;
            }
            '"' | '\'' if !literal[i] => {
                let prev = previous(chars, &actions, i);
                let next = chars.get(i + 1).copied();
                if let Some(new) = quote(ch, prev, next, &chars[i + 1..]) {
                    actions[i] = Action::Replace(new);
                }
            }
            _ => {}
        }
        i += 1;
    }
    actions
}

/// The character before position `i` as it will read after earlier
/// replacements (so a quote after an opening quote sees `“`, not `"`).
fn previous(chars: &[char], actions: &[Action], i: usize) -> Option<char> {
    (0..i).rev().find_map(|j| match actions[j] {
        Action::Drop => None,
        Action::Replace(new) => Some(new),
        Action::Keep => Some(chars[j]),
    })
}

/// Characters after which a quote opens: start, space, or opening context.
fn opens_after(prev: Option<char>) -> bool {
    prev.is_none_or(|ch| {
        ch.is_whitespace()
            || matches!(
                ch,
                '(' | '[' | '{' | '<' | '\u{2013}' | '\u{2014}' | '-' | '/'
            )
            || matches!(ch, '\u{201C}' | '\u{2018}' | '"' | '\'')
    })
}

/// Characters before which a quote closes (when it does not open).
fn closes_before(next: char) -> bool {
    matches!(
        next,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '\u{201D}' | '\u{2019}'
    )
}

fn quote(ch: char, prev: Option<char>, next: Option<char>, rest: &[char]) -> Option<char> {
    let prev_space = prev.is_none_or(char::is_whitespace);
    let next_space = next.is_none_or(char::is_whitespace);
    if prev_space && next_space {
        // Space on both sides: a stray mark, or an inch/foot sign. Leave it.
        return None;
    }
    let opening = if opens_after(prev) && !next_space {
        true
    } else if next_space || next.is_some_and(closes_before) {
        false
    } else {
        // Between punctuation and a word, as in key="value" or label:'x', a
        // quote opens; after a word or a closing quote it closes.
        !prev.is_some_and(|c| c.is_alphanumeric() || matches!(c, '\u{201D}' | '\u{2019}'))
    };
    if ch == '"' {
        return Some(if opening { '\u{201C}' } else { '\u{201D}' });
    }
    if opening {
        // Elided decade or year ('90s, '26), but not a quoted two-digit
        // number such as '10'.
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 2
            && rest
                .get(2)
                .is_none_or(|c| *c == 's' || (!c.is_alphanumeric() && *c != '\''))
        {
            return Some('\u{2019}');
        }
        if leading_elision(rest) {
            return Some('\u{2019}');
        }
        return Some('\u{2018}');
    }
    // After a word or closing punctuation: apostrophe or closing quote,
    // which are the same character.
    Some('\u{2019}')
}

/// A word that conventionally starts with an apostrophe: 'tis, 'twas, 'til,
/// 'em, 'n' (as in rock 'n' roll) and 'cause.
fn leading_elision(rest: &[char]) -> bool {
    let len = rest.iter().take_while(|c| c.is_alphabetic()).count();
    if rest.get(len).is_some_and(|c| c.is_alphanumeric()) {
        return false;
    }
    let word: String = rest[..len].iter().collect::<String>().to_lowercase();
    matches!(word.as_str(), "tis" | "twas" | "til" | "em" | "n" | "cause")
}

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::parse_markdown;

    fn smart(src: &str) -> Document {
        let mut doc = parse_markdown(src);
        smarten_punctuation(&mut doc);
        doc
    }

    fn text(src: &str) -> String {
        fn walk(inlines: &[Inline], out: &mut String) {
            for inline in inlines {
                match inline {
                    Inline::Text(text) => out.push_str(text),
                    Inline::Code(code) => {
                        out.push('`');
                        out.push_str(code);
                        out.push('`');
                    }
                    Inline::Emphasis(children)
                    | Inline::Strong(children)
                    | Inline::Strikethrough(children) => walk(children, out),
                    Inline::Link { content, .. } => walk(content, out),
                    Inline::SoftBreak | Inline::HardBreak => out.push(' '),
                    _ => {}
                }
            }
        }
        let doc = smart(src);
        let mut out = String::new();
        if let Some(Block::Paragraph(inlines) | Block::Heading { inlines, .. }) = doc.blocks.first()
        {
            walk(inlines, &mut out);
        }
        out
    }

    #[test]
    fn quotes_curl_by_context() {
        assert_eq!(
            text(r#"She said "hello" to me."#),
            "She said \u{201C}hello\u{201D} to me."
        );
        assert_eq!(
            text("It's 'quoted' here."),
            "It\u{2019}s \u{2018}quoted\u{2019} here."
        );
        assert_eq!(
            text(r#""'Nested,' she said.""#),
            "\u{201C}\u{2018}Nested,\u{2019} she said.\u{201D}"
        );
        assert_eq!(text("The students' work."), "The students\u{2019} work.");
        assert_eq!(text("Back in '90s music."), "Back in \u{2019}90s music.");
        assert_eq!(
            text(r#"("parenthetical")"#),
            "(\u{201C}parenthetical\u{201D})"
        );
        assert_eq!(text(r#"A 6 " gap stays."#), "A 6 \" gap stays.");
    }

    #[test]
    fn quotes_see_neighbours_across_emphasis_links_and_code() {
        assert_eq!(text(r#""*word*""#), "\u{201C}word\u{201D}");
        assert_eq!(
            text(r#"See "[the docs](https://e.com/a'b)"."#),
            "See \u{201C}the docs\u{201D}."
        );
        assert_eq!(text("`Vec`'s length"), "`Vec`\u{2019}s length");
        assert_eq!(text("A **bold**'s edge"), "A bold\u{2019}s edge");
    }

    #[test]
    fn quote_direction_follows_both_neighbours() {
        for (source, expected) in [
            ("'10' and '42'", "\u{2018}10\u{2019} and \u{2018}42\u{2019}"),
            (r#"key="value""#, "key=\u{201C}value\u{201D}"),
            (r#"label:"x""#, "label:\u{201C}x\u{201D}"),
            (r#"He said,"Hi""#, "He said,\u{201C}Hi\u{201D}"),
            (r#"Say "" now"#, "Say \u{201C}\u{201D} now"),
            (
                r#"He wrote "as follows:" and"#,
                "He wrote \u{201C}as follows:\u{201D} and",
            ),
            (r#""...and so""#, "\u{201C}\u{2026}and so\u{201D}"),
            (
                "'Tis rock 'n' roll, 'til 'em.",
                "\u{2019}Tis rock \u{2019}n\u{2019} roll, \u{2019}til \u{2019}em.",
            ),
            ("the '26 election", "the \u{2019}26 election"),
            ("5'10\" tall", "5\u{2019}10\u{201D} tall"),
        ] {
            assert_eq!(text(source), expected, "{source}");
        }
    }

    #[test]
    fn a_raw_line_break_reads_as_a_space() {
        let mut doc = parse_markdown("one<br>\"two\"");
        smarten_punctuation(&mut doc);
        let Block::Paragraph(inlines) = &doc.blocks[0] else {
            panic!()
        };
        assert!(
            inlines.contains(&Inline::Text("\u{201C}two\u{201D}".into())),
            "{inlines:?}"
        );
    }

    #[test]
    fn urls_and_email_addresses_stay_exact() {
        assert_eq!(
            text("See <https://example.com/a--b...c> now."),
            "See https://example.com/a--b...c now."
        );
        assert_eq!(
            text("Visit www.example.com/p--q... or mail <foo--bar@example.com>..."),
            "Visit www.example.com/p--q\u{2026} or mail foo--bar@example.com\u{2026}"
        );
        assert_eq!(
            text(r#"Plain "https://e.com/x--y" and a--b."#),
            "Plain \u{201C}https://e.com/x--y\u{201D} and a\u{2013}b."
        );
        assert_eq!(
            text("[an -- aside](https://e.com/--a)"),
            "an \u{2013} aside",
            "ordinary link text is still prose"
        );
    }

    #[test]
    fn links_follow_headings_whose_ids_change() {
        let doc = smart(
            "## 2019--2020 Results\n\n## Pre---and post\n\n# Don't Panic -- Really...\n\n\
             [r](#2019-2020-results) [p](#pre-and-post) [x](#dont-panic----really) \
             [q](?v=1#2019-2020-results) [o](#elsewhere) [e](https://e.com/#pre-and-post)\n",
        );
        let ids = crate::html::heading_identifiers(&doc);
        let ids: Vec<_> = ids.headings.iter().flatten().cloned().collect();
        assert_eq!(
            ids,
            ["20192020-results", "preand-post", "dont-panic-really"]
        );
        let Block::Paragraph(inlines) = &doc.blocks[3] else {
            panic!()
        };
        let dests: Vec<_> = inlines
            .iter()
            .filter_map(|inline| match inline {
                Inline::Link { dest, .. } => Some(dest.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            dests,
            [
                "#20192020-results",
                "#preand-post",
                "#dont-panic-really",
                "?v=1#20192020-results",
                "#elsewhere",
                "https://e.com/#pre-and-post",
            ]
        );
    }

    #[test]
    fn dashes_and_ellipses() {
        assert_eq!(text("pages 10--12"), "pages 10\u{2013}12");
        assert_eq!(text("wait---what"), "wait\u{2014}what");
        assert_eq!(text("and so..."), "and so\u{2026}");
        assert_eq!(
            text("a----b and c....d"),
            "a----b and c....d",
            "longer runs are left alone"
        );
        assert_eq!(text("well-known"), "well-known");
        assert_eq!(
            text(r#"--"quoted"--"#),
            "\u{2013}\u{201C}quoted\u{201D}\u{2013}"
        );
    }

    #[test]
    fn code_math_html_and_destinations_stay_exact() {
        let doc = smart(
            "Use `\"--flag\"` and $a'$ in [\"x\"](https://e.com/--a?q=1 \"t's\").\n\n\
             ```\nlet s = \"--\";\n```\n\n<p>\"raw\"</p>\n\n![it's \"alt\"](i.png)\n",
        );
        let Block::Paragraph(inlines) = &doc.blocks[0] else {
            panic!()
        };
        assert!(inlines.contains(&Inline::Code("\"--flag\"".into())));
        assert!(inlines.contains(&Inline::Math("a'".into())));
        let link = inlines.iter().find_map(|inline| match inline {
            Inline::Link {
                dest,
                title,
                content,
            } => Some((dest, title, content)),
            _ => None,
        });
        let (dest, title, content) = link.unwrap();
        assert_eq!(dest, "https://e.com/--a?q=1");
        assert_eq!(title.as_deref(), Some("t's"));
        assert_eq!(content, &vec![Inline::Text("\u{201C}x\u{201D}".into())]);
        assert!(matches!(&doc.blocks[1], Block::CodeBlock { code, .. } if code.contains("\"--\"")));
        assert!(matches!(&doc.blocks[2], Block::HtmlBlock(html) if html.contains("\"raw\"")));
        let Block::Paragraph(image) = &doc.blocks[3] else {
            panic!()
        };
        assert!(matches!(&image[0], Inline::Image { alt, .. } if alt == "it's \"alt\""));
    }

    #[test]
    fn every_prose_container_is_covered_and_the_transform_is_idempotent() {
        let src = "# \"Title\"\n\n> \"quote\"\n\n- \"item\"\n\n| \"a\" |\n|---|\n| \"b\" |\n\n\
                   Term \"t\"\n: \"def\"\n\nNote[^n].\n\n[^n]: \"note\"\n\n\
                   ## A--B\n\n[to](#a-b) 'Tis 'n' '90s <https://e.com/a--b>\n";
        let once = smart(src);
        let rendered = format!("{once:?}");
        assert!(
            !rendered.contains("\\\""),
            "every straight quote curled: {rendered}"
        );
        let mut twice = once.clone();
        smarten_punctuation(&mut twice);
        assert_eq!(once, twice);
    }
}
