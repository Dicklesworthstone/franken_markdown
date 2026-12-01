//! Entity syntax owns its terminators before sequence statements are split.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use franken_markdown::diagrams::figure_svg_with_alt;

#[test]
fn escaped_entities_keep_their_final_semicolons_and_decode_exactly_once() {
    for (source, decoded, escaped) in [
        ("&amp;lt;", "&lt;", "&amp;lt;"),
        ("&amp;amp;lt;", "&amp;lt;", "&amp;amp;lt;"),
        ("&amp;#59;", "&;", "&amp;;"),
        ("&#38;lt;", "&lt;", "&amp;lt;"),
        ("&#x26;lt;", "&lt;", "&amp;lt;"),
        ("#38;lt;", "&lt;", "&amp;lt;"),
        ("&#35;59;", "#59;", "#59;"),
    ] {
        let code = format!(
            "sequenceDiagram\naccTitle: {source}\naccDescr: literal {source}\n\
             participant A as {source}\nA->>B: {source};B-->>A: after\n"
        );
        let (svg, alt) = figure_svg_with_alt(&code, "mermaid").unwrap();
        assert_eq!(alt, format!("{decoded} — literal {decoded}"), "{source}");
        assert!(
            svg.contains(&format!("<title>{escaped}</title>")),
            "{source}"
        );
        assert!(
            svg.contains(&format!("<desc>literal {escaped}</desc>")),
            "{source}"
        );
        assert!(svg.contains(&format!(">{escaped}</text>")), "{source}");
        assert!(
            svg.contains(">after</text>"),
            "{source}: real separator was consumed"
        );
    }
}

#[test]
fn real_statement_separators_and_invalid_numeric_references_keep_their_meaning() {
    let code = "sequenceDiagram;A->>B: &amp;;B-->>A: &lt;;A->>B: #59;;B-->>A: done";
    let (svg, _) = figure_svg_with_alt(code, "mermaid").unwrap();
    for label in ["&amp;", "&lt;", ";", "done"] {
        assert!(svg.contains(&format!(">{label}</text>")), "missing {label}");
    }
    for invalid in ["&#0;", "&#xD800;", "&#x110000;"] {
        let source = format!("sequenceDiagram\naccTitle: {invalid}\nA->>B: hi");
        assert!(figure_svg_with_alt(&source, "mermaid").is_none());
    }
}

#[test]
fn ordinary_words_after_escaped_markers_do_not_consume_statement_separators() {
    for (source, escaped) in [
        ("&amp;done", "&amp;done"),
        ("&#35;done", "#done"),
        ("&amp;amp;done", "&amp;amp;done"),
    ] {
        let code = format!("sequenceDiagram\nA->>B: {source};B-->>A: after\n");
        let (svg, _) = figure_svg_with_alt(&code, "mermaid").unwrap();
        assert!(svg.contains(&format!(">{escaped}</text>")), "{source}");
        assert!(
            svg.contains(">after</text>"),
            "{source}: real separator was consumed"
        );
    }

    let code = "sequenceDiagram\naccTitle: &UnknownEntity;\nA->>B: hello\n";
    let (_, alt) = figure_svg_with_alt(code, "mermaid").unwrap();
    assert_eq!(alt, "&UnknownEntity;");
}
