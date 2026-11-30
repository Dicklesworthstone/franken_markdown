//! Word-level review preserves both authored revisions and rich inline context.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::diff::{DiffBlock, DiffInline, DocumentDiff, compute_diff};
use franken_markdown::{Block, Document, Inline, parse_markdown};

fn compare(old: &str, new: &str) -> DocumentDiff {
    compute_diff(
        &parse_markdown(old),
        &parse_markdown(new),
        "before",
        "after",
    )
}

fn text_document(text: String) -> Document {
    Document {
        blocks: vec![Block::Paragraph(vec![Inline::Text(text)])],
    }
}

fn inlines(block: &Block) -> &[Inline] {
    match block {
        Block::Paragraph(inlines) | Block::Heading { inlines, .. } => inlines,
        _ => panic!("expected an inline block"),
    }
}

fn revision(diff: &DocumentDiff, after: bool) -> Vec<Inline> {
    assert_eq!(diff.blocks.len(), 1);
    match &diff.blocks[0] {
        DiffBlock::Unchanged(block) => inlines(block).to_vec(),
        DiffBlock::Modified { inline_diff, .. } => inline_diff
            .iter()
            .filter_map(|change| match change {
                DiffInline::Unchanged(inline) => Some(inline.clone()),
                DiffInline::Inserted(inline) if after => Some(inline.clone()),
                DiffInline::Deleted(inline) if !after => Some(inline.clone()),
                _ => None,
            })
            .collect(),
        _ => panic!("expected one unchanged or modified block"),
    }
}

/// Independent semantic replay: adjacent text fragments may coalesce, but every
/// character retains its exact enclosing formats/URL/title and opaque objects.
fn reading(inlines: &[Inline]) -> Vec<(String, String)> {
    fn walk(inlines: &[Inline], context: &str, out: &mut Vec<(String, String)>) {
        for inline in inlines {
            let child = match inline {
                Inline::Emphasis(inner) => Some(("em".to_owned(), inner)),
                Inline::Strong(inner) => Some(("strong".to_owned(), inner)),
                Inline::Strikethrough(inner) => Some(("strike".to_owned(), inner)),
                Inline::Link {
                    dest,
                    title,
                    content,
                } => Some((format!("link({dest:?},{title:?})"), content)),
                _ => None,
            };
            if let Some((label, children)) = child
                && !children.is_empty()
            {
                walk(children, &format!("{context}/{label}"), out);
            } else if let Inline::Text(text) = inline {
                let key = format!("{context}/text");
                if let Some((previous_key, previous_text)) = out.last_mut()
                    && *previous_key == key
                {
                    previous_text.push_str(text);
                } else {
                    out.push((key, text.clone()));
                }
            } else {
                out.push((format!("{context}/object"), format!("{inline:?}")));
            }
        }
    }
    let mut out = Vec::new();
    walk(inlines, "", &mut out);
    out
}

fn assert_revisions(diff: &DocumentDiff, old: &Document, new: &Document) {
    assert_eq!(
        reading(&revision(diff, false)),
        reading(inlines(&old.blocks[0]))
    );
    assert_eq!(
        reading(&revision(diff, true)),
        reading(inlines(&new.blocks[0]))
    );
    if let DiffBlock::Modified {
        old: before,
        new: after,
        ..
    } = &diff.blocks[0]
    {
        assert_eq!(before.as_ref(), &old.blocks[0]);
        assert_eq!(after.as_ref(), &new.blocks[0]);
    }
}

#[test]
fn one_word_edits_keep_sentence_and_heading_context() {
    for prefix in ["", "## "] {
        let old = format!("{prefix}The quick brown fox jumps over the lazy dog.");
        let new = format!("{prefix}The quick red fox jumps over the lazy dog.");
        let diff = compare(&old, &new);
        assert_eq!(
            (diff.stats.words_deleted, diff.stats.words_inserted),
            (1, 1)
        );
        let DiffBlock::Modified { inline_diff, .. } = &diff.blocks[0] else {
            panic!("expected a modification");
        };
        assert_eq!(
            inline_diff,
            &[
                DiffInline::Unchanged(Inline::Text("The quick ".into())),
                DiffInline::Deleted(Inline::Text("brown".into())),
                DiffInline::Inserted(Inline::Text("red".into())),
                DiffInline::Unchanged(Inline::Text(" fox jumps over the lazy dog.".into())),
            ]
        );
        assert_revisions(&diff, &parse_markdown(&old), &parse_markdown(&new));
        assert!(
            diff.to_json()
                .contains("\"words_inserted\":1,\"words_deleted\":1")
        );
    }
}

#[test]
fn nested_styles_and_link_labels_refine_only_the_changed_word() {
    for (old, new) in [
        (
            "The **_quick brown fox_** sleeps.",
            "The **_quick red fox_** sleeps.",
        ),
        (
            "The ~~quick brown fox~~ sleeps.",
            "The ~~quick red fox~~ sleeps.",
        ),
        (
            "See [the **installation** guide](manual.md \"Owner's \\\"guide\\\"\") before starting.",
            "See [the **setup** guide](manual.md \"Owner's \\\"guide\\\"\") before starting.",
        ),
        (
            "We review this change today.",
            "We review **this** change today.",
        ),
    ] {
        let diff = compare(old, new);
        assert_eq!(
            (diff.stats.words_deleted, diff.stats.words_inserted),
            (1, 1),
            "{old}"
        );
        assert_revisions(&diff, &parse_markdown(old), &parse_markdown(new));
    }
}

#[test]
fn matching_words_cannot_hide_changed_formats_urls_or_titles() {
    for (old, new) in [
        ("Use *the guide* today.", "Use **the guide** today."),
        (
            "Use [the guide](/old) today.",
            "Use [the guide](/new) today.",
        ),
        (
            "Use [the guide](/same \"old\") today.",
            "Use [the guide](/same \"new\") today.",
        ),
        (
            "Use **[the guide](/old)** today.",
            "Use **[the guide](/new)** today.",
        ),
    ] {
        let diff = compare(old, new);
        assert_eq!(
            (diff.stats.words_deleted, diff.stats.words_inserted),
            (2, 2),
            "{old}"
        );
        assert_revisions(&diff, &parse_markdown(old), &parse_markdown(new));
        let DiffBlock::Modified { inline_diff, .. } = &diff.blocks[0] else {
            panic!("expected a modification");
        };
        assert!(
            inline_diff
                .iter()
                .filter_map(|change| match change {
                    DiffInline::Unchanged(inline) => Some(inline),
                    _ => None,
                })
                .all(|inline| matches!(inline, Inline::Text(_)))
        );
    }
}

#[test]
fn whitespace_unicode_and_breaks_replay_without_normalization() {
    let old = text_document("cafe\u{301}\tα 👩‍👩‍👧‍👦\u{a0}before\r\n尾".into());
    let new = text_document("cafe\u{301}\tα 👩‍👩‍👧‍👦\u{a0}after\r\n尾".into());
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (1, 1)
    );
    assert_revisions(&diff, &old, &new);

    let old = text_document("same\twords\r\nand\u{a0}spaces".into());
    let new = text_document("same  words\nand\u{2003}spaces".into());
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(diff.stats.modified_blocks, 1);
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (0, 0)
    );
    assert_revisions(&diff, &old, &new);

    let old = "Same  \nbefore\nfinish.";
    let new = "Same  \nafter\nfinish.";
    let diff = compare(old, new);
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (1, 1)
    );
    assert_revisions(&diff, &parse_markdown(old), &parse_markdown(new));
    assert!(revision(&diff, false).contains(&Inline::HardBreak));
    assert!(revision(&diff, false).contains(&Inline::SoftBreak));
}

#[test]
fn opaque_objects_are_never_split_into_prose_tokens() {
    let objects = vec![
        Inline::Code("literal  code".into()),
        Inline::Math(r"\text{literal math}".into()),
        Inline::DisplayMath(r"\text{display math}".into()),
        Inline::Html("<span>".into()),
        Inline::Html("</span>".into()),
        Inline::Image {
            dest: "figure.svg".into(),
            title: Some("figure title".into()),
            alt: "Figure alt".into(),
        },
        Inline::FootnoteRef { id: "note".into() },
    ];
    let document = |word: &str| {
        let mut nodes = vec![Inline::Text(format!("Shared {word} "))];
        nodes.extend(objects.iter().cloned());
        nodes.push(Inline::Text(" unchanged ending.".into()));
        Document {
            blocks: vec![Block::Paragraph(nodes)],
        }
    };
    let old = document("before");
    let new = document("after");
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (1, 1)
    );
    assert_revisions(&diff, &old, &new);
    let DiffBlock::Modified { inline_diff, .. } = &diff.blocks[0] else {
        panic!("expected a modification");
    };
    for object in objects {
        assert!(inline_diff.contains(&DiffInline::Unchanged(object)));
    }

    let old = compare("Keep `a  b` here.", "Keep `a  c` here.");
    assert_eq!((old.stats.words_deleted, old.stats.words_inserted), (2, 2));
    let DiffBlock::Modified { inline_diff, .. } = &old.blocks[0] else {
        panic!("expected a modification");
    };
    assert!(inline_diff.contains(&DiffInline::Deleted(Inline::Code("a  b".into()))));
    assert!(inline_diff.contains(&DiffInline::Inserted(Inline::Code("a  c".into()))));
}

/// An ordinary word insert/delete-distance recurrence, independent of the
/// production LCS, whitespace projection, context interning, and backtracking.
fn word_distance(old: &[&str], new: &[&str]) -> usize {
    let mut previous: Vec<usize> = (0..=new.len()).collect();
    for (i, left) in old.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, right) in new.iter().enumerate() {
            row.push(if left == right {
                previous[j]
            } else {
                (previous[j + 1] + 1).min(row[j] + 1)
            });
        }
        previous = row;
    }
    previous[new.len()]
}

#[test]
fn repeated_words_match_an_independent_edit_distance_and_replay_every_short_revision() {
    let mut cases = vec![Vec::<&str>::new()];
    for length in 1..=4u32 {
        for mut encoded in 0..3usize.pow(length) {
            let mut words = Vec::new();
            for _ in 0..length {
                words.push(["one", "two", "three"][encoded % 3]);
                encoded /= 3;
            }
            cases.push(words);
        }
    }
    for old_words in &cases {
        for new_words in &cases {
            let old = text_document(old_words.join(" "));
            let new = text_document(new_words.join(" "));
            let diff = compute_diff(&old, &new, "old", "new");
            assert_eq!(
                diff.stats.words_deleted + diff.stats.words_inserted,
                word_distance(old_words, new_words),
                "{old_words:?} -> {new_words:?}"
            );
            assert_revisions(&diff, &old, &new);
        }
    }
}

#[test]
fn long_lightly_edited_prose_keeps_the_unchanged_middle() {
    let middle: String = (0..6_000).map(|index| format!("word{index} ")).collect();
    let old = text_document(format!("old {middle}before"));
    let new = text_document(format!("new {middle}after"));
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (2, 2)
    );
    assert_revisions(&diff, &old, &new);
    assert_eq!(compute_diff(&old, &new, "old", "new"), diff);
}

#[test]
fn token_depth_and_attribute_expansion_limits_keep_the_complete_original_comparison() {
    let shared = "word ".repeat(40_000);
    let old = text_document(format!("{shared}before"));
    let new = text_document(format!("{shared}after"));
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (40_001, 40_001)
    );
    assert_revisions(&diff, &old, &new);

    let nested = |word: &str| {
        let mut node = Inline::Text(word.into());
        for _ in 0..140 {
            node = Inline::Strong(vec![node]);
        }
        Document {
            blocks: vec![Block::Paragraph(vec![node])],
        }
    };
    let old = nested("before");
    let new = nested("after");
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (1, 1)
    );
    assert_revisions(&diff, &old, &new);
    let DiffBlock::Modified { inline_diff, .. } = &diff.blocks[0] else {
        panic!("expected a modification");
    };
    assert_eq!(inline_diff.len(), 2);

    // Repeating a large URL around every small fragment must not amplify
    // owned output without a bound, nor leak partially updated word counts.
    let destination = format!("/{}", "a".repeat(2 * 1024 * 1024));
    let linked = |words: &str| Document {
        blocks: vec![Block::Paragraph(vec![Inline::Link {
            dest: destination.clone(),
            title: None,
            content: vec![Inline::Text(words.into())],
        }])],
    };
    let old = linked("one old two old three old four");
    let new = linked("one new two new three new four");
    let diff = compute_diff(&old, &new, "old", "new");
    assert_eq!(
        (diff.stats.words_deleted, diff.stats.words_inserted),
        (7, 7)
    );
    assert_eq!(revision(&diff, false), inlines(&old.blocks[0]));
    assert_eq!(revision(&diff, true), inlines(&new.blocks[0]));
}
