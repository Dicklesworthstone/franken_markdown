//! Mathematical islands inside TeX groups stay inside their authored formula.
//! Expectations use the original source and an explicit AST, not a second parser.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::parse::{destination_spans, parse_inlines};
use franken_markdown::{
    Block, Document, Inline, Profile, parse_markdown, parse_markdown_profiled,
    parse_markdown_spanned, parse_markdown_with_profile,
};

fn text(value: &str) -> Inline {
    Inline::Text(value.into())
}

fn formula(value: &str, display: bool) -> Inline {
    if display {
        Inline::DisplayMath(value.into())
    } else {
        Inline::Math(value.into())
    }
}

fn assert_paragraph(source: &str, expected: Vec<Inline>) -> Document {
    assert_eq!(parse_inlines(source), expected, "{source:?}");
    let document = parse_markdown(source);
    assert_eq!(document.blocks, [Block::Paragraph(expected)], "{source:?}");
    assert_eq!(parse_markdown_profiled(source).document, document);
    assert_eq!(parse_markdown_spanned(source).to_document(), document);
    for profile in [Profile::CommonMarkGfm, Profile::GfmPlus] {
        assert_eq!(parse_markdown_with_profile(source, Some(profile)), document);
    }
    document
}

#[test]
fn nested_text_islands_keep_the_complete_single_or_double_dollar_formula() {
    for tex in [
        r"x=1\text{ if $n_1>0$ and $m^2=4$}",
        r"\textbf{Case $k_j$: \textit{positive}}",
        r"\frac{\text{$n$}}{x}",
        r"x_{\text{{case $n$} and $m$}}",
        r"\text{escaped \} $x$ and \{ bracket}",
        r"\text{$$x$$} + y",
        r"\text{USD $5 and $\alpha$} + x",
    ] {
        for (delimiter, display) in [("$", false), ("$$", true)] {
            let source = format!("Before {delimiter}{tex}{delimiter} after.");
            assert_paragraph(
                &source,
                vec![text("Before "), formula(tex, display), text(" after.")],
            );
        }
    }
}

#[test]
fn math_groups_do_not_grant_hidden_markdown_or_steal_an_enclosing_link() {
    let tex = r"x\text{ if $n_1>0$ and [hidden](/wrong) ![hidden](wrong.png) [^secret]}";
    for (delimiter, display) in [("$", false), ("$$", true)] {
        let source = format!("[{delimiter}{tex}{delimiter}](/right)");
        assert_paragraph(
            &source,
            vec![Inline::Link {
                dest: "/right".into(),
                title: None,
                content: vec![formula(tex, display)],
            }],
        );
        let destinations = destination_spans(&source);
        assert_eq!(destinations.len(), 1, "{source:?}: {destinations:?}");
        assert_eq!(destinations[0].dest, "/right");
        assert_eq!(&source[destinations[0].range.clone()], "/right");
    }
}

#[test]
fn group_owned_pipes_preserve_table_headers_rows_and_original_destinations() {
    for (delimiter, display) in [("$", false), ("$$", true)] {
        let tex = r"P(A|B)+\text{{case $n|x$} and $m$ [hidden](/wrong)}";
        let source = format!(
            "| {delimiter}{tex}{delimiter} | Résultat |\r\n| --- | --- |\r\n| {delimiter}{tex}{delimiter} | [café](/réel) |\r\n"
        );
        let document = parse_markdown(&source);
        assert_eq!(parse_markdown_profiled(&source).document, document);
        let spanned = parse_markdown_spanned(&source);
        assert_eq!(spanned.to_document(), document);
        assert_eq!(
            spanned.blocks[0].span.slice(&source),
            Some(source.trim_end())
        );
        let Block::Table(table) = &document.blocks[0] else {
            panic!("formula broke its table: {document:?}");
        };
        assert_eq!(
            table.head,
            [vec![formula(tex, display)], vec![text("Résultat")]]
        );
        assert_eq!(
            table.rows,
            [vec![
                vec![formula(tex, display)],
                vec![Inline::Link {
                    dest: "/réel".into(),
                    title: None,
                    content: vec![text("café")],
                }],
            ]]
        );
        let destinations = destination_spans(&source);
        assert_eq!(destinations.len(), 1);
        assert_eq!(destinations[0].dest, "/réel");
        assert_eq!(&source[destinations[0].range.clone()], "/réel");
    }
}

#[test]
fn unclosed_price_groups_do_not_hide_formatting_or_borrow_a_later_formula() {
    for price in ["$5 {", r"$5 \text{", "$5 {nested {$3}", r"$5 {escaped \}"] {
        let source = format!("Costs {price} and **kept** $x = 1$.");
        assert_paragraph(
            &source,
            vec![
                text(&format!("Costs {} and ", price.replace(r"\}", "}"))),
                Inline::Strong(vec![text("kept")]),
                text(" "),
                formula("x = 1", false),
                text("."),
            ],
        );
    }
}

#[test]
fn prose_braces_and_escaped_braces_do_not_change_dollar_ownership() {
    for source in ["{Cost $5 and **kept** $x$}", r"\{Cost $5 and **kept** $x$}"] {
        assert_paragraph(
            source,
            vec![
                text("{Cost $5 and "),
                Inline::Strong(vec![text("kept")]),
                text(" "),
                formula("x", false),
                text("}"),
            ],
        );
    }
    // Only a complete group can hide dollars. Keep the prior recoverable
    // treatment of malformed TeX when its ordinary delimiter is unambiguous.
    assert_paragraph("$x{y$", vec![formula("x{y", false)]);
    assert_paragraph(
        r"$\{price **kept** $x$",
        vec![
            text(concat!("$", "{price ")),
            Inline::Strong(vec![text("kept")]),
            text(" "),
            formula("x", false),
        ],
    );
}

#[test]
fn an_unclosed_outer_formula_leaves_following_markdown_live() {
    let source = r"Before $x\text{if $n$} **kept** [guide](/ok)";
    let parsed = parse_inlines(source);
    assert!(
        parsed
            .iter()
            .any(|inline| matches!(inline, Inline::Strong(_))),
        "{parsed:?}"
    );
    let destinations = destination_spans(source);
    assert_eq!(destinations.len(), 1);
    assert_eq!(destinations[0].dest, "/ok");
    assert_eq!(&source[destinations[0].range.clone()], "/ok");
}

#[test]
fn thousands_of_nested_price_groups_keep_later_links_within_the_work_budget() {
    let prices = format!("{}{}", "$5{".repeat(4096), "}".repeat(4096));
    let source = format!("{prices} **kept** [guide](/ok) and $x$.");
    assert_paragraph(
        &source,
        vec![
            text(&format!("{prices} ")),
            Inline::Strong(vec![text("kept")]),
            text(" "),
            Inline::Link {
                dest: "/ok".into(),
                title: None,
                content: vec![text("guide")],
            },
            text(" and "),
            formula("x", false),
            text("."),
        ],
    );
    assert!(parse_markdown_spanned(&source).diagnostics.is_empty());
    assert_eq!(destination_spans(&source).len(), 1);
}
