//! Container continuation is shared by every renderer and source-aware editor.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::{
    Block, HtmlOptions, Inline, parse_markdown, parse_markdown_spanned, render_html,
};

fn paragraph(text: &str) -> Block {
    Block::Paragraph(vec![Inline::Text(text.to_owned())])
}

fn first_item(source: &str) -> Vec<Block> {
    let document = parse_markdown(source);
    let Block::List(list) = &document.blocks[0] else {
        panic!("expected list: {source:?}: {document:?}");
    };
    assert_eq!(list.items.len(), 1, "{source:?}");
    list.items[0].blocks.clone()
}

#[test]
fn dedented_blocks_follow_the_list_instead_of_becoming_item_content() {
    for outside in [
        "# Outside",
        "> Outside",
        "```\nOutside\n```",
        "~~~\nOutside\n~~~",
        "<div>Outside</div>",
        "***",
    ] {
        let source = format!("- item\n{outside}\n");
        let document = parse_markdown(&source);
        assert_eq!(document.blocks.len(), 2, "{source:?}: {document:?}");
        assert_eq!(first_item(&source), vec![paragraph("item")]);
        assert_eq!(document.blocks[1..], parse_markdown(outside).blocks);
    }
}

#[test]
fn completed_nonparagraph_blocks_cannot_lazily_capture_outside_prose() {
    for body in [
        "# Heading",
        "Title\n  ===",
        "```\n  code\n  ```",
        "~~~\n  code\n  ~~~",
        "    indented code",
        "<!-- comment\n  body\n  -->",
        "<div>\n  body",
        "$$\n  x + y\n  $$",
        "| A | B |\n  | --- | --- |\n  | a | b |",
        "[^note]: Note body",
    ] {
        let source = format!("- {body}\noutside\n");
        let document = parse_markdown(&source);
        assert_eq!(document.blocks.len(), 2, "{source:?}: {document:?}");
        assert_eq!(document.blocks[1], paragraph("outside"), "{source:?}");
    }
}

#[test]
fn task_markers_do_not_hide_the_actual_first_block_from_continuation_rules() {
    for task in ["[ ]", "[x]", "[X]"] {
        for body in ["# Heading", "```\n  code\n  ```", "> # Heading"] {
            let source = format!("- {task} {body}\noutside\n");
            let document = parse_markdown(&source);
            assert_eq!(document.blocks.len(), 2, "{source:?}: {document:?}");
            assert_eq!(document.blocks[1], paragraph("outside"));
            let Block::List(list) = &document.blocks[0] else {
                panic!("list")
            };
            assert_eq!(list.items[0].task, Some(task != "[ ]"));
        }
    }
    assert_eq!(parse_markdown("- [ ] task\ncontinued\n").blocks.len(), 1);
}

#[test]
fn unclosed_list_fences_end_at_their_container_boundary() {
    for marker in ["- ", "1. ", "23) "] {
        let indent = " ".repeat(marker.len());
        for fence in ["```", "~~~"] {
            let source = format!("{marker}{fence}\n{indent}literal\noutside\n");
            let document = parse_markdown(&source);
            assert_eq!(document.blocks.len(), 2, "{source:?}: {document:?}");
            assert_eq!(document.blocks[1], paragraph("outside"));
            assert_eq!(
                first_item(&source),
                vec![Block::CodeBlock {
                    lang: None,
                    code: "literal\n".into()
                }],
                "{source:?}"
            );
        }
    }
}

#[test]
fn a_dedented_closing_fence_begins_a_new_top_level_fence() {
    let source = "- ```\n  literal\n```\noutside\n";
    let document = parse_markdown(source);
    assert_eq!(document.blocks.len(), 2, "{document:?}");
    assert_eq!(
        document.blocks[1],
        Block::CodeBlock {
            lang: None,
            code: "outside\n".into()
        }
    );
    assert_eq!(
        first_item(source),
        vec![Block::CodeBlock {
            lang: None,
            code: "literal\n".into()
        }]
    );
}

#[test]
fn nested_fences_and_quotes_do_not_turn_literal_content_into_lazy_prose() {
    for body in [
        "- ```\n    literal",
        "1. ~~~\n     literal",
        "> ```\n  > literal",
        "> <pre>\n  > literal",
        "- # Heading",
        "> # Heading",
        "- title\n    ===",
    ] {
        let source = format!("- {body}\noutside\n");
        let document = parse_markdown(&source);
        assert_eq!(document.blocks.len(), 2, "{source:?}: {document:?}");
        assert_eq!(document.blocks[1], paragraph("outside"));
    }
}

#[test]
fn valid_lazy_paragraphs_remain_inside_all_open_containers() {
    for source in [
        "- first\ncontinued\n",
        "- $$x$$ text\ncontinued\n",
        "- first\n      hanging\ncontinued\n",
        "- - first\ncontinued\n",
        "- 1. first\ncontinued\n",
        "- > first\ncontinued\n",
        "- - > first\ncontinued\n",
        "- ```\n  code\n  ```\n  first\ncontinued\n",
        "- first\n=\ncontinued\n",
        "- first\n  - child\n    hanging\ncontinued\n",
    ] {
        let document = parse_markdown(source);
        assert_eq!(document.blocks.len(), 1, "{source:?}: {document:?}");
        let html = render_html(source, &HtmlOptions::default()).unwrap();
        let continued = html
            .find("continued</li>")
            .or_else(|| html.find("continued</p>"));
        assert!(continued.is_some(), "{source:?}: {document:?}");
        assert!(
            continued.unwrap() < html.rfind("</ul>").unwrap(),
            "{source:?}"
        );
    }
}

#[test]
fn properly_indented_block_starters_still_belong_to_the_item() {
    for body in [
        "# Heading\n  text",
        "first\n  > quote",
        "first\n  ```\n  literal\n  ```",
        "first\n  <div>\n  body\n  </div>",
        "first\n  - child\n    # Heading\n    text",
    ] {
        let source = format!("- {body}\n");
        let document = parse_markdown(&source);
        assert_eq!(document.blocks.len(), 1, "{source:?}: {document:?}");
    }
}

#[test]
fn fenced_blank_lines_do_not_loosen_the_containing_list_or_lose_spaces() {
    let source = "- ```\n  literal\n    \n  next\n  ```\n- item\n";
    let document = parse_markdown(source);
    let Block::List(list) = &document.blocks[0] else {
        panic!("list")
    };
    assert!(list.tight);
    assert_eq!(list.items.len(), 2);
    assert_eq!(
        list.items[0].blocks,
        vec![Block::CodeBlock {
            lang: None,
            code: "literal\n  \nnext\n".into(),
        }]
    );
}

#[test]
fn source_spans_stop_at_the_same_boundary_as_the_semantic_list() {
    let source = "- ```\r\n  café\r\n# Outside\r\n\r\n[link](/target)\r\n";
    let spanned = parse_markdown_spanned(source);
    assert_eq!(spanned.blocks.len(), 3, "{spanned:?}");
    assert_eq!(
        spanned.blocks[0].span.slice(source),
        Some("- ```\r\n  café")
    );
    assert_eq!(spanned.blocks[1].span.slice(source), Some("# Outside"));
    assert_eq!(
        spanned.blocks[2].span.slice(source),
        Some("[link](/target)")
    );
    assert_eq!(spanned.to_document(), parse_markdown(source));
}

#[test]
fn destination_collection_uses_corrected_list_and_code_ownership() {
    let source = "- ```\n  [literal](/not-a-link)\n[real](/réal#heading)\n";
    let destinations = franken_markdown::parse::destination_spans(source);
    assert_eq!(destinations.len(), 1, "{destinations:?}");
    assert_eq!(destinations[0].dest, "/réal#heading");
    assert_eq!(&source[destinations[0].range.clone()], "/réal#heading");
    let html = render_html(source, &HtmlOptions::default()).unwrap();
    assert!(html.contains("[literal](/not-a-link)"));
    assert!(html.contains("</ul>\n<p><a href=\"/r%C3%A9al#heading\">real</a></p>"));
}

#[test]
fn list_fences_do_not_steal_real_reference_definitions_or_define_code_examples() {
    for code in ["```", "~~~"] {
        for close in ["", &format!("  {code}\n")] {
            let source =
                format!("- {code}\n  [fake]: /literal\n{close}[real]: /target\n\n[fake] [real]\n");
            let html = render_html(&source, &HtmlOptions::default()).unwrap();
            assert!(html.contains("[fake]: /literal"), "{source:?}");
            assert!(
                html.contains("[fake] <a href=\"/target\">real</a>"),
                "{source:?}"
            );
            assert!(!html.contains("href=\"/literal\""), "{source:?}");
            let destinations = franken_markdown::parse::destination_spans(&source);
            assert_eq!(destinations.len(), 1, "{source:?}: {destinations:?}");
            assert_eq!(destinations[0].dest, "/target");
        }
    }
}

#[test]
fn reference_titles_preserve_lazy_paragraph_continuation() {
    for definition in [
        "[ref]: /target\n  \"a title\"",
        "[ref]: /target\n  \"a multiline\n  title\"",
        "[ref]:\n  /target\n  'a title'",
    ] {
        let source = format!("- {definition}\noutside [ref]\n");
        let document = parse_markdown(&source);
        assert_eq!(document.blocks.len(), 1, "{source:?}: {document:?}");
        let blocks = first_item(&source);
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("remaining paragraph")
        };
        assert!(
            matches!(&inlines[1], Inline::Link { dest, title: Some(_), .. } if dest == "/target")
        );
    }
}

#[test]
fn container_reference_precedence_follows_source_order() {
    let definitions = [
        ("> [ref]: /quote", "/quote"),
        ("- [ref]: /list", "/list"),
        ("[^n]: [ref]: /note", "/note"),
        ("[ref]: /top", "/top"),
    ];
    for (first, first_dest) in definitions {
        for (second, second_dest) in definitions {
            if first_dest == second_dest {
                continue;
            }
            let source = format!("{first}\n\n{second}\n\n[ref]\n");
            let document = parse_markdown(&source);
            let Block::Paragraph(inlines) = document.blocks.last().unwrap() else {
                panic!("reference use")
            };
            assert!(
                matches!(&inlines[..], [Inline::Link { dest, .. }] if dest == first_dest),
                "{source:?}: {document:?}"
            );
        }
    }
}

#[test]
fn nested_definitions_keep_first_definition_order_and_exact_destination_spans() {
    let source = "- first\n\n  [ref]: /nested\n\n[ref]: /later\n\n[ref]\n";
    let html = render_html(source, &HtmlOptions::default()).unwrap();
    assert!(html.contains("href=\"/nested\">ref</a>"));
    let destinations = franken_markdown::parse::destination_spans(source);
    assert_eq!(destinations.len(), 2, "{destinations:?}");
    for (span, expected) in destinations.iter().zip(["/nested", "/later"]) {
        assert_eq!(span.dest, expected);
        assert_eq!(&source[span.range.clone()], expected);
    }
}

#[test]
fn official_commonmark_list_and_hard_break_examples_preserve_ast_spans_and_surfaces() {
    // CommonMark 0.31.2 examples 308, 309 (lists) and 642, 643 (hard line breaks).
    let ex308 = "- foo\n- bar\n\n<!-- -->\n\n- baz\n- bim\n";
    let ex309 = "-   foo\n\n    notcode\n\n-   foo\n\n<!-- -->\n\n    code\n";
    let ex642 = "<a href=\"foo  \nbar\">\n";
    let ex643 = "<a href=\"foo\\\nbar\">\n";

    let trusted = HtmlOptions {
        allow_raw_html: true,
        ..HtmlOptions::default()
    };
    let trusted_wasm = franken_markdown::wasm::WasmRenderOptions {
        allow_raw_html: true,
        ..Default::default()
    };

    let cases: [(&str, &str); 4] = [
        (
            ex308,
            "<ul>\n<li>foo</li>\n<li>bar</li>\n</ul>\n<!-- -->\n<ul>\n<li>baz</li>\n<li>bim</li>\n</ul>\n",
        ),
        (
            ex309,
            "<ul>\n<li>\n<p>foo</p>\n<p>notcode</p>\n</li>\n<li>\n<p>foo</p>\n</li>\n</ul>\n<!-- -->\n<pre><code>code\n</code></pre>\n",
        ),
        (ex642, "<p><a href=\"foo  \nbar\"></p>\n"),
        (ex643, "<p><a href=\"foo\\\nbar\"></p>\n"),
    ];

    for (source, expected_trusted) in cases {
        let doc = parse_markdown(source);
        assert_eq!(
            franken_markdown::parse_markdown_profiled(source).document,
            doc,
            "{source:?}"
        );
        let spanned = parse_markdown_spanned(source);
        assert!(spanned.diagnostics.is_empty(), "{source:?}");
        assert_eq!(spanned.to_document(), doc, "{source:?}");
        for block in &spanned.blocks {
            assert!(block.span.start <= block.span.end && block.span.end <= source.len());
        }
        assert_eq!(
            franken_markdown::html::render_fragment(&doc.blocks, &trusted),
            expected_trusted,
            "{source:?}"
        );
        let native_safe =
            franken_markdown::render_html_document(&doc, &HtmlOptions::default()).unwrap();
        let wasm_safe = franken_markdown::wasm::render_html(source, &Default::default()).unwrap();
        assert_eq!(wasm_safe.bytes, native_safe.as_bytes(), "{source:?}");
        let native_trusted = franken_markdown::render_html_document(&doc, &trusted).unwrap();
        let wasm_trusted = franken_markdown::wasm::render_html(source, &trusted_wasm).unwrap();
        assert_eq!(wasm_trusted.bytes, native_trusted.as_bytes(), "{source:?}");
        let (_, _, svg_warnings) =
            franken_markdown::svg::render_svg_with_diagnostics(&doc, &Default::default());
        assert!(svg_warnings.is_empty(), "{source:?}: {svg_warnings:?}");
        let epub = franken_markdown::epub::render_epub(&doc, &HtmlOptions::default()).unwrap();
        assert!(!epub.is_empty(), "{source:?}");
    }

    // Exact AST structure for 308: two tight lists separated by HtmlBlock comment.
    let doc308 = parse_markdown(ex308);
    assert_eq!(doc308.blocks.len(), 3);
    assert!(matches!(&doc308.blocks[0], Block::List(list) if list.tight && list.items.len() == 2));
    assert_eq!(doc308.blocks[1], Block::HtmlBlock("<!-- -->".into()));
    assert!(matches!(&doc308.blocks[2], Block::List(list) if list.tight && list.items.len() == 2));
    let safe308 = franken_markdown::html::render_fragment(&doc308.blocks, &HtmlOptions::default());
    assert_eq!(safe308.matches("<ul>").count(), 2);

    // Exact AST structure for 309: loose list, HtmlBlock comment, indented CodeBlock.
    let doc309 = parse_markdown(ex309);
    assert_eq!(doc309.blocks.len(), 3);
    let Block::List(list309) = &doc309.blocks[0] else {
        panic!("expected list for ex309");
    };
    assert!(!list309.tight);
    assert_eq!(list309.items.len(), 2);
    assert_eq!(
        list309.items[0].blocks,
        vec![paragraph("foo"), paragraph("notcode")]
    );
    assert_eq!(list309.items[1].blocks, vec![paragraph("foo")]);
    assert_eq!(doc309.blocks[1], Block::HtmlBlock("<!-- -->".into()));
    assert_eq!(
        doc309.blocks[2],
        Block::CodeBlock {
            lang: None,
            code: "code\n".into(),
        }
    );
    let safe309 = franken_markdown::html::render_fragment(&doc309.blocks, &HtmlOptions::default());
    assert!(safe309.contains("<pre><code>code\n</code></pre>"));
    assert!(safe309.contains("<p>notcode</p>"));

    // Exact AST structure for 642/643: multi-line HTML tags contain no HardBreak.
    for (source, raw) in [
        (ex642, "<a href=\"foo  \nbar\">"),
        (ex643, "<a href=\"foo\\\nbar\">"),
    ] {
        let doc = parse_markdown(source);
        assert_eq!(
            doc.blocks,
            vec![Block::Paragraph(vec![Inline::Html(raw.into())])]
        );
        let safe = franken_markdown::html::render_fragment(&doc.blocks, &HtmlOptions::default());
        assert!(!safe.contains("<br"), "{source:?}: {safe}");
    }

    // Sibling nested and escaped forms: blockquote/list/footnote splits and adjacent real breaks.
    let quoted = "> - foo\n> - bar\n>\n> <!-- -->\n>\n> - baz\n> - bim\n";
    let quoted_doc = parse_markdown(quoted);
    assert!(matches!(
        quoted_doc.blocks.as_slice(),
        [Block::BlockQuote(inner)] if inner.len() == 3
            && matches!(inner[0], Block::List(_))
            && matches!(inner[1], Block::HtmlBlock(_))
            && matches!(inner[2], Block::List(_))
    ));
    let nested_split = "- outer\n\n  - one\n\n  <!-- -->\n\n  - two\n";
    let nested_doc = parse_markdown(nested_split);
    let Block::List(outer) = &nested_doc.blocks[0] else {
        panic!("expected outer list");
    };
    assert_eq!(
        outer.items[0]
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::List(_)))
            .count(),
        2
    );
    let adjacent_breaks = "line1  \n<a href=\"foo  \nbar\">text</a>\\\nline2\n";
    let adj_doc = parse_markdown(adjacent_breaks);
    let Block::Paragraph(inlines) = &adj_doc.blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(
        inlines
            .iter()
            .filter(|i| matches!(i, Inline::HardBreak))
            .count(),
        2
    );
    assert!(
        inlines
            .iter()
            .any(|i| matches!(i, Inline::Html(h) if h == "<a href=\"foo  \nbar\">"))
    );
}
