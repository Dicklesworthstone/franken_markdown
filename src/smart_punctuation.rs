//! Opt-in typographic punctuation ("smart punctuation") as an AST transform.
//!
//! [`smarten_punctuation`] rewrites the text of a parsed [`Document`]:
//! straight double and single quotes become curly quotes, an apostrophe
//! inside or after a word becomes `’`, `--` becomes an en dash, `---` an em
//! dash and `...` an ellipsis. It never touches code spans, code blocks,
//! math, raw HTML, link destinations, link titles or image alt text, so
//! source code and URLs stay byte-exact.
//!
//! Every renderer reads the same transformed document, so HTML, PDF, EPUB
//! and SVG agree. Quote direction is decided over each paragraph, heading,
//! table cell or definition as one stream of characters, so a quote next to
//! emphasis, a link or a code span sees its real neighbours: `"*word*"`
//! becomes `“*word*”`. Code spans, math and images count as word characters
//! (so `` `Vec`'s `` takes an apostrophe), and line breaks count as spaces.
//!
//! Limits: a backslash-escaped quote (`\"`) is indistinguishable from a
//! plain one after parsing and is curled too; runs of four or more hyphens
//! or dots are left alone, as are quotes with space on both sides.

use crate::ast::{Block, DefinitionItem, Document, Inline};

/// Apply typographic punctuation to every prose run of `doc`; see the module
/// documentation for exactly what changes. Idempotent.
pub fn smarten_punctuation(doc: &mut Document) {
    smarten_blocks(&mut doc.blocks);
}

fn smarten_blocks(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph(inlines) => smarten_inlines(inlines),
            Block::BlockQuote(children)
            | Block::FootnoteDefinition {
                blocks: children, ..
            } => {
                smarten_blocks(children);
            }
            Block::List(list) => {
                for item in &mut list.items {
                    smarten_blocks(&mut item.blocks);
                }
            }
            Block::Table(table) => {
                for cell in table.head.iter_mut().chain(table.rows.iter_mut().flatten()) {
                    smarten_inlines(cell);
                }
            }
            Block::DefinitionList(items) => {
                for DefinitionItem { terms, definitions } in items {
                    for run in terms.iter_mut().chain(definitions.iter_mut()) {
                        smarten_inlines(run);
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
            Inline::Code(_)
            | Inline::Math(_)
            | Inline::Image { .. }
            | Inline::FootnoteRef { .. } => {
                out.push(Piece::Context(WORD));
            }
            Inline::SoftBreak | Inline::HardBreak | Inline::DisplayMath(_) => {
                out.push(Piece::Context(' '));
            }
            // Raw HTML is transparent: a tag between a word and its quote
            // must not change the quote's direction.
            Inline::Html(_) => {}
        }
    }
}

/// What to do with one character of the stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Keep,
    Replace(char),
    Drop,
}

fn smarten_inlines(inlines: &mut [Inline]) {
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
            Piece::Context(ch) => {
                chars.push(*ch);
                owner.push(None);
            }
        }
    }
    let actions = plan(&chars, &owner);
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
            Piece::Context(_) => cursor += 1,
        }
    }
}

fn needs_work(text: &str) -> bool {
    text.contains(['"', '\'']) || text.contains("--") || text.contains("...")
}

/// Decide every character's action. Multi-character sequences (dashes,
/// ellipses) are replaced only when they lie inside one text piece.
fn plan(chars: &[char], owner: &[Option<usize>]) -> Vec<Action> {
    let mut actions = vec![Action::Keep; chars.len()];
    let run_len = |start: usize, ch: char| {
        chars[start..]
            .iter()
            .zip(&owner[start..])
            .take_while(|(c, o)| **c == ch && **o == owner[start])
            .count()
    };
    let mut i = 0;
    while i < chars.len() {
        if owner[i].is_none() {
            i += 1;
            continue;
        }
        let ch = chars[i];
        match ch {
            '-' | '.' => {
                // Runs are consumed whole, so "----" or "...." is left alone
                // rather than partly converted.
                let len = run_len(i, ch);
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
                i += len;
                continue;
            }
            '"' | '\'' => {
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

fn quote(ch: char, prev: Option<char>, next: Option<char>, rest: &[char]) -> Option<char> {
    let next_is_space = next.is_none_or(char::is_whitespace);
    let opening = opens_after(prev);
    if opening && next_is_space {
        // Space on both sides: a stray mark, or an inch/foot sign. Leave it.
        return None;
    }
    if ch == '"' {
        return Some(if opening { '\u{201C}' } else { '\u{201D}' });
    }
    if opening {
        // Elided decade or year: '90s, '26.
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 2
            && rest
                .get(2)
                .is_none_or(|c| !c.is_alphanumeric() || *c == 's')
        {
            return Some('\u{2019}');
        }
        return Some('\u{2018}');
    }
    // After a word or closing punctuation: apostrophe or closing quote,
    // which are the same character.
    Some('\u{2019}')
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
                   Term \"t\"\n: \"def\"\n\nNote[^n].\n\n[^n]: \"note\"\n";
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
