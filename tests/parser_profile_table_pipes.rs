//! GFM assigns table cells before parsing code spans and formulas.
#![allow(clippy::panic)]

use franken_markdown::parse::{destination_spans_with_profile, document_link_targets_with_profile};
use franken_markdown::{
    Block, Inline, Profile, parse_markdown_profiled_with_profile,
    parse_markdown_spanned_with_profile, parse_markdown_with_profile,
};

#[test]
fn unescaped_pipes_split_gfm_cells_before_inline_parsing() {
    let source = "| Example | Details |\n| --- | --- |\n\
        | `A|B` | [tail](/tail) |\n\
        | $P(A|B)$ | [math](/math) |\n\
        | `A\\|B` | [kept](/ok) |\n";
    for profile in [Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus), None] {
        let document = parse_markdown_with_profile(source, profile);
        assert_eq!(
            parse_markdown_spanned_with_profile(source, profile).to_document(),
            document
        );
        assert_eq!(
            parse_markdown_profiled_with_profile(source, profile).document,
            document
        );
        let [Block::Table(table)] = &document.blocks[..] else {
            panic!("expected a table for {profile:?}: {document:?}");
        };
        let spans = destination_spans_with_profile(source, profile);
        let urls: Vec<_> = spans
            .iter()
            .map(|span| &source[span.range.clone()])
            .collect();
        if profile == Some(Profile::CommonMarkGfm) {
            assert_eq!(
                table.rows[0],
                [
                    vec![Inline::Text("`A".into())],
                    vec![Inline::Text("B`".into())]
                ]
            );
            assert_eq!(
                table.rows[1],
                [
                    vec![Inline::Text("$P(A".into())],
                    vec![Inline::Text("B)$".into())]
                ]
            );
            assert_eq!(urls, ["/ok"]);
        } else {
            assert_eq!(table.rows[0][0], [Inline::Code("A|B".into())]);
            assert_eq!(table.rows[1][0], [Inline::Math("P(A|B)".into())]);
            assert_eq!(urls, ["/tail", "/math", "/ok"]);
        }
        assert_eq!(table.rows[2][0], [Inline::Code("A|B".into())]);
    }
}

#[test]
fn header_width_controls_reference_scope_in_nested_containers() {
    for source in [
        "| `A|B` | Info |\n|---|---|\n[ref]: /manual\n\n[ref]",
        "> | `A|B` | Info |\n> |---|---|\n> [ref]: /manual\n\n[ref]",
        "- | `A|B` | Info |\n  |---|---|\n  [ref]: /manual\n\n[ref]",
    ] {
        for profile in [Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus), None] {
            let document = parse_markdown_with_profile(source, profile);
            let spans = destination_spans_with_profile(source, profile);
            let Some(Block::Paragraph(last)) = document.blocks.last() else {
                panic!("expected final reference paragraph: {document:?}");
            };
            if profile == Some(Profile::CommonMarkGfm) {
                assert_eq!(last, &[Inline::Text("[ref]".into())]);
                assert!(spans.is_empty());
            } else {
                assert!(matches!(&last[..], [Inline::Link { dest, .. }] if dest == "/manual"));
                assert_eq!(spans.len(), 1);
                assert_eq!(&source[spans[0].range.clone()], "/manual");
            }
        }
    }
}

#[test]
fn clickable_destinations_keep_escaped_pipes_in_the_source_range() {
    let source = "> | Code | Documentation |\r\n> | --- | --- |\r\n\
        > | `café\\|b` | [café](/résumé\\|draft) |\r\n\
        > | `A|B` | [overflow](/extra) |";
    let targets: Vec<_> = document_link_targets_with_profile(source, Some(Profile::CommonMarkGfm))
        .map(|(range, destination)| (&source[range], destination))
        .collect();
    assert_eq!(
        targets,
        [(r"/résumé\|draft", String::from("/résumé|draft"))]
    );
}
