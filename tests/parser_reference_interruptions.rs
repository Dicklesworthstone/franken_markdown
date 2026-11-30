//! Multiline reference probes cannot consume a different Markdown block.
//! Structural expectations were checked against CommonMark.js 0.31.2
//! (cb2c2303d3550ec6ef28ceb2841f148e8761eebf); no oracle is a dependency.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::ast::{List, ListItem};
use franken_markdown::parse::{
    destination_spans_with_profile, parse_document_profiled_with_profile,
    parse_document_spanned_with_profile, parse_document_with_profile,
    reference_label_spans_with_profile,
};
use franken_markdown::{Block, Document, Inline, Profile};

const PROFILES: [Option<Profile>; 3] = [None, Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus)];

fn text(value: &str) -> Inline {
    Inline::Text(value.into())
}

fn link(label: &str, destination: &str, title: Option<&str>) -> Inline {
    Inline::Link {
        dest: destination.into(),
        title: title.map(str::to_owned),
        content: vec![text(label)],
    }
}

fn document(source: &str, profile: Option<Profile>) -> Document {
    let parsed = parse_document_with_profile(source, profile);
    assert_eq!(
        parse_document_profiled_with_profile(source, profile).document,
        parsed
    );
    assert_eq!(
        parse_document_spanned_with_profile(source, profile).to_document(),
        parsed
    );
    parsed
}

fn source_in_container(source: &str, first: &str, continuation: &str) -> String {
    source
        .lines()
        .enumerate()
        .map(|(index, line)| format!("{}{line}\n", if index == 0 { first } else { continuation }))
        .collect()
}

fn in_container(blocks: Vec<Block>, first: &str) -> Vec<Block> {
    match first {
        "" => blocks,
        "> " => vec![Block::BlockQuote(blocks)],
        "- " => vec![Block::List(List {
            ordered: false,
            start: 1,
            tight: true,
            items: vec![ListItem { task: None, blocks }],
        })],
        "> - " => vec![Block::BlockQuote(in_container(blocks, "- "))],
        "- > " => in_container(vec![Block::BlockQuote(blocks)], "- "),
        _ => unreachable!(),
    }
}

#[test]
fn an_unfinished_destination_cannot_expose_fenced_examples_or_their_resources() {
    let literal = "[hidden](/wrong)\n![asset](secret.png)\n[phantom]: /shadow\n";
    for profile in PROFILES {
        for fence in ["~~~", "```"] {
            for (first, continuation) in [
                ("", ""),
                ("> ", "> "),
                ("- ", "  "),
                ("> - ", ">   "),
                ("- > ", "  > "),
            ] {
                let body = format!("[r]:\n{fence}rust\n{literal}{fence}\n");
                let source = format!(
                    "{}\n[r] [phantom] [safe](/actual)\n",
                    source_in_container(&body, first, continuation)
                );
                let mut expected = in_container(
                    vec![
                        Block::Paragraph(vec![text("[r]:")]),
                        Block::CodeBlock {
                            lang: Some("rust".into()),
                            code: literal.into(),
                        },
                    ],
                    first,
                );
                expected.push(Block::Paragraph(vec![
                    text("[r] [phantom] "),
                    link("safe", "/actual", None),
                ]));
                assert_eq!(document(&source, profile).blocks, expected, "{source:?}");
                let destinations = destination_spans_with_profile(&source, profile);
                assert_eq!(destinations.len(), 1, "{source:?}: {destinations:?}");
                assert_eq!(destinations[0].dest, "/actual");
                assert_eq!(&source[destinations[0].range.clone()], "/actual");
                assert!(reference_label_spans_with_profile(&source, profile).is_empty());
                let diagnostics = parse_document_spanned_with_profile(&source, profile).diagnostics;
                assert_eq!(diagnostics.len(), 1, "{source:?}: {diagnostics:?}");
                assert_eq!(diagnostics[0].span.slice(&source), Some("[r]:"));
            }
        }
    }
}

#[test]
fn same_line_and_next_line_titles_cannot_cross_a_fence() {
    for profile in PROFILES {
        for (open, close) in [('"', '"'), ('\'', '\''), ('(', ')')] {
            for separator in [" ", "\n"] {
                let source = format!(
                    "[r]: /wrong{separator}{open}unfinished\n~~~rust\n[hidden](/secret)\nend{close}\n~~~\n\n[r]: /actual\n\n[r]\n"
                );
                let parsed = document(&source, profile);
                let expected_destination = if separator == " " {
                    "/actual"
                } else {
                    "/wrong"
                };
                assert_eq!(parsed.blocks.len(), 3, "{source:?}: {parsed:?}");
                assert_eq!(
                    parsed.blocks[1],
                    Block::CodeBlock {
                        lang: Some("rust".into()),
                        code: format!("[hidden](/secret)\nend{close}\n"),
                    }
                );
                assert_eq!(
                    parsed.blocks[2],
                    Block::Paragraph(vec![link("r", expected_destination, None)])
                );
                let destinations = destination_spans_with_profile(&source, profile);
                assert!(destinations.iter().all(|span| span.dest != "/secret"));
                assert_eq!(destinations.len(), if separator == " " { 1 } else { 2 });
            }
        }
    }
}

#[test]
fn unfinished_labels_and_titles_preserve_heading_list_quote_and_html_boundaries() {
    for profile in PROFILES {
        for prefix in ["[unfinished", "[broken]:", "[broken]: /wrong \"unfinished"] {
            for boundary in [
                "# Keep",
                "## Keep",
                "1. Keep",
                "- Keep",
                "> Keep",
                "<div>\nKeep\n</div>",
                "<!-- Keep -->",
            ] {
                let source = format!("{prefix}\n{boundary}\nend\"\n\n[safe](/actual)\n");
                let parsed = document(&source, profile);
                assert!(parsed.blocks.len() >= 3, "{source:?}: {parsed:?}");
                assert_eq!(
                    parsed.blocks[0],
                    Block::Paragraph(vec![text(prefix)]),
                    "{source:?}"
                );
                assert!(
                    matches!(
                        (&parsed.blocks[1], boundary.as_bytes()[0]),
                        (Block::Heading { .. }, b'#')
                            | (Block::List(_), b'1' | b'-')
                            | (Block::BlockQuote(_), b'>')
                            | (Block::HtmlBlock(_), b'<')
                    ),
                    "{source:?}: {:?}",
                    parsed.blocks[1]
                );
                let destinations = destination_spans_with_profile(&source, profile);
                assert_eq!(destinations.len(), 1, "{source:?}: {destinations:?}");
                assert_eq!(destinations[0].dest, "/actual");
            }
        }
    }
}

#[test]
fn setext_underlines_cannot_become_hidden_reference_urls() {
    for profile in PROFILES {
        for (underline, level) in [("=", 1), ("===", 1), ("-", 2), ("---", 2)] {
            let source = format!("[r]:\n{underline}\n\n[r]\n");
            assert_eq!(
                document(&source, profile).blocks,
                [
                    Block::Heading {
                        level,
                        inlines: vec![text("[r]:")]
                    },
                    Block::Paragraph(vec![text("[r]")]),
                ],
                "{source:?}"
            );
            assert!(destination_spans_with_profile(&source, profile).is_empty());
        }
    }
}

#[test]
fn actual_paragraph_continuations_keep_valid_multiline_references() {
    for profile in PROFILES {
        for (continuation, decoded) in [
            ("    # heading", "    # heading"),
            ("    ~~~ fence", "    ~~~ fence"),
            (r"\# heading", "# heading"),
            (r"\``` fence", "``` fence"),
            ("2. ordered text", "2. ordered text"),
            ("*", "*"),
            ("<span>inline HTML</span>", "<span>inline HTML</span>"),
        ] {
            let source = format!("[r]: /actual \"first\n{continuation}\nlast\"\n\n[r]\n");
            let title = format!("first\n{decoded}\nlast");
            assert_eq!(
                document(&source, profile).blocks,
                [Block::Paragraph(vec![link("r", "/actual", Some(&title))]),],
                "{source:?}"
            );
        }
        for destination in ["/actual", "    /actual", r"\```", "    ~~~", "<span>"] {
            let source = format!("[r]:\n{destination}\n\n[r]\n");
            let parsed = document(&source, profile);
            assert!(
                matches!(&parsed.blocks[..], [Block::Paragraph(inlines)] if matches!(&inlines[..], [Inline::Link { .. }])),
                "{source:?}: {parsed:?}"
            );
            assert_eq!(destination_spans_with_profile(&source, profile).len(), 1);
        }
    }
}

#[test]
fn original_unicode_crlf_spans_follow_the_blocks_that_survive() {
    let source =
        "\u{feff}> [réf]:\r\n> ~~~rust\r\n> [hidden](/faux)\r\n> ~~~\r\n\r\n[café](/réel)\r\n";
    for profile in PROFILES {
        let spanned = parse_document_spanned_with_profile(source, profile);
        assert_eq!(spanned.to_document(), document(source, profile));
        assert_eq!(spanned.blocks.len(), 2);
        assert_eq!(
            spanned.blocks[0].span.slice(source),
            Some("> [réf]:\r\n> ~~~rust\r\n> [hidden](/faux)\r\n> ~~~")
        );
        assert_eq!(spanned.blocks[1].span.slice(source), Some("[café](/réel)"));
        assert_eq!(spanned.diagnostics.len(), 1);
        assert_eq!(spanned.diagnostics[0].span.slice(source), Some("[réf]:"));
        let destinations = destination_spans_with_profile(source, profile);
        assert_eq!(destinations.len(), 1);
        assert_eq!(destinations[0].dest, "/réel");
        assert_eq!(&source[destinations[0].range.clone()], "/réel");
    }
}

#[test]
fn many_interrupted_candidates_cannot_define_links_from_literal_code() {
    let part = "[broken]:\n~~~\n[phantom]: /hidden\n~~~\n\n";
    let source = format!("{}[phantom] [safe](/actual)\n", part.repeat(1024));
    let parsed = document(&source, None);
    assert_eq!(parsed.blocks.len(), 2049);
    assert_eq!(
        parsed.blocks.last(),
        Some(&Block::Paragraph(vec![
            text("[phantom] "),
            link("safe", "/actual", None)
        ]))
    );
    let destinations = destination_spans_with_profile(&source, None);
    assert_eq!(destinations.len(), 1);
    assert_eq!(destinations[0].dest, "/actual");
}
