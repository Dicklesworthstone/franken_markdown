//! A lazy line continues a paragraph. It cannot convert it into a table.
#![allow(clippy::unwrap_used, clippy::panic)]

use franken_markdown::parse::{destination_spans_with_profile, reference_label_spans};
use franken_markdown::{
    Block, HtmlOptions, Inline, PdfOptions, Profile, parse_markdown,
    parse_markdown_profiled_with_profile, parse_markdown_spanned_with_profile,
    parse_markdown_with_profile, render_html, render_pdf_document,
};

fn leaf(mut blocks: &[Block]) -> &Block {
    loop {
        match blocks {
            [Block::BlockQuote(inner)] => blocks = inner,
            [Block::List(list)] if list.items.len() == 1 => blocks = &list.items[0].blocks,
            [block] => return block,
            other => panic!("expected one nested block, got {other:?}"),
        }
    }
}

#[test]
fn a_lazy_delimiter_cannot_discard_text_or_create_reference_definitions() {
    // The last link would be silently discarded as an excess table cell.
    // The next line would then be eligible to define an unrelated reference.
    for (start, missing, explicit) in [
        ("> ", "", "> "),
        ("- ", "", "  "),
        ("23. ", "   ", "    "),
        ("> - ", "", ">   "),
        ("> - ", "> ", ">   "),
        ("- > ", "  ", "  > "),
        ("- - ", "  ", "    "),
        ("> > ", "> ", "> > "),
    ] {
        for (header, delimiter) in [("A | B", "---|---"), ("A", "|:---:|")] {
            let body = format!(
                "{start}{header}\r\n{missing}{delimiter}\r\n{explicit}C | D | [kept](/réal)\r\n{explicit}[r]: /phantom"
            );
            let source = format!("\u{feff}{body}\r\n\r\n[r]\r\n");
            for profile in [None, Some(Profile::CommonMarkGfm)] {
                let parsed = parse_markdown_with_profile(&source, profile);
                let spanned = parse_markdown_spanned_with_profile(&source, profile);
                assert_eq!(spanned.to_document(), parsed);
                assert_eq!(
                    parse_markdown_profiled_with_profile(&source, profile).document,
                    parsed
                );
                assert_eq!(parsed.blocks.len(), 2, "{source:?}: {parsed:?}");
                assert_eq!(
                    spanned.blocks[0].span.slice(&source).unwrap().trim_end(),
                    body
                );
                assert_eq!(spanned.blocks[1].span.slice(&source), Some("[r]"));
                assert!(
                    matches!(leaf(&parsed.blocks[..1]), Block::Paragraph(_)),
                    "{source:?}: {parsed:?}"
                );
                assert_eq!(
                    parsed.blocks[1],
                    Block::Paragraph(vec![Inline::Text("[r]".into())])
                );
                let links = destination_spans_with_profile(&source, profile);
                assert_eq!(links.len(), 1, "{source:?}: {links:?}");
                assert_eq!(&source[links[0].range.clone()], "/réal");
            }
            assert!(reference_label_spans(&source).is_empty());
        }
    }
}

#[test]
fn lazy_lines_keep_the_paragraph_open_through_nested_lists_and_quotes() {
    for source in [
        "> A | B\n---|---\nmore",
        "- A | B\n---|---\nmore",
        "> - A | B\n---|---\nmore",
        "- - A | B\n---|---\nmore",
        "> - A | B\n> ---|---\nmore",
        "> - A | B\n> prose\n>   ---|---\nmore",
        "- > A | B\n  prose\n  > ---|---\nmore",
        "> A | B\n\t---|---\nmore",
    ] {
        let parsed = parse_markdown(source);
        let Block::Paragraph(inlines) = leaf(&parsed.blocks) else {
            panic!("{source:?}: {parsed:?}");
        };
        assert_eq!(
            inlines.last(),
            Some(&Inline::Text("more".into())),
            "{source:?}"
        );
        assert_eq!(inlines[inlines.len() - 3], Inline::Text("---|---".into()));
    }
}

#[test]
fn a_fully_marked_delimiter_still_opens_a_table_and_ends_laziness() {
    for source in [
        "> A | B\n> ---|---\nmore",
        "- A | B\n  ---|---\nmore",
        "> - A | B\n>   ---|---\nmore",
        "- > A | B\n  > ---|---\nmore",
        "- A | B\n\t---|---\nmore",
    ] {
        let parsed = parse_markdown(source);
        assert_eq!(parsed.blocks.len(), 2, "{source:?}: {parsed:?}");
        assert!(matches!(leaf(&parsed.blocks[..1]), Block::Table(_)));
        assert_eq!(
            parsed.blocks[1],
            Block::Paragraph(vec![Inline::Text("more".into())])
        );
    }
}

#[test]
fn a_lazy_delimiter_keeps_the_original_link_in_native_and_browser_outputs() {
    let source = "- A | B  \n---|---\n  C | D | [kept](/real)\n  [r]: /phantom\n\n[r]";
    let html = render_html(source, &HtmlOptions::default()).unwrap();
    assert!(
        html.contains("A | B<br>\n---|---\nC | D | <a href=\"/real\">kept</a>\n[r]: /phantom"),
        "{html}"
    );
    assert!(!html.contains("href=\"/phantom\""));
    let browser = franken_markdown::wasm::WasmRenderOptions::default();
    assert_eq!(
        franken_markdown::wasm::render_html(source, &browser)
            .unwrap()
            .bytes,
        html.as_bytes()
    );
    let pdf = render_pdf_document(&parse_markdown(source), &PdfOptions::default()).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/URI (/real)"));
    assert!(!text.contains("/URI (/phantom)"));
    assert_eq!(
        franken_markdown::wasm::render_pdf(source, &browser)
            .unwrap()
            .bytes,
        pdf
    );
}
