//! Publications use the same admission decision as the public diagram API.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::FontFamily;
use franken_markdown::dep_invalidation::FlowSession;
use franken_markdown::diagrams::{DiagramErrorKind, render_diagram_checked};
use franken_markdown::display::DisplayItem;
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::pdf::verification_text_layer;
use franken_markdown::{
    HtmlOptions, PdfOptions, RenderWarning, parse_markdown, render_html_document,
    render_html_document_to_writer, render_pdf_with_diagnostics,
};

fn fenced(source: &str) -> String {
    format!("```mermaid\n{source}\n```\n")
}

#[test]
fn html_and_streaming_preserve_source_and_explain_the_same_refusal() {
    for source in [
        "mindmap\nroot",
        "graph TD\nA[broken <script>alert(1)</script>",
        "classDiagram\nclass A {\n+bad(",
        "erDiagram\nA ||--o{ B",
    ] {
        let expected_error = render_diagram_checked(source, "mermaid").unwrap_err();
        let document = parse_markdown(&fenced(source));
        let options = HtmlOptions::default();
        let html = render_html_document(&document, &options).unwrap();
        let mut streamed = Vec::new();
        render_html_document_to_writer(&document, &options, &mut streamed).unwrap();
        assert_eq!(streamed, html.as_bytes());
        assert!(html.contains("Diagram retained as source:"));
        assert!(html.contains(expected_error.code()));
        assert!(html.contains(expected_error.message));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("class=\"fmd-diagram-wrapper\""));
        assert!(html.contains("<pre><code class=\"language-mermaid\">"));
        // Mermaid source is syntax-highlighted. Compare decoded code text,
        // allowing only the renderer's span markup to surround source bytes.
        let payload = html
            .split_once("<pre><code class=\"language-mermaid\">")
            .unwrap()
            .1
            .split_once("</code></pre>")
            .unwrap()
            .0;
        let mut in_tag = false;
        let visible: String = payload
            .chars()
            .filter(|&ch| {
                if ch == '<' {
                    in_tag = true;
                    false
                } else if ch == '>' {
                    in_tag = false;
                    false
                } else {
                    !in_tag
                }
            })
            .collect();
        let visible = visible
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&");
        assert_eq!(visible, format!("{source}\n"));
    }
}

#[test]
fn successful_diagrams_and_ordinary_code_have_no_failure_notice() {
    for markdown in [
        fenced("graph TD\nA-->B"),
        "```rust\nlet x = 1;\n```\n".to_owned(),
    ] {
        let document = parse_markdown(&markdown);
        let html = render_html_document(&document, &HtmlOptions::default()).unwrap();
        assert!(!html.contains("Diagram retained as source:"));
        let mut streamed = Vec::new();
        render_html_document_to_writer(&document, &HtmlOptions::default(), &mut streamed).unwrap();
        assert_eq!(streamed, html.as_bytes());
    }
}

#[test]
fn pdf_diagnostics_distinguish_unsupported_malformed_and_budget_source_panels() {
    let excessive = format!("graph TD\n{}", "A-->B\n".repeat(1025));
    for (source, expected) in [
        ("mindmap\nroot", DiagramErrorKind::Unsupported),
        ("graph TD\nA[broken", DiagramErrorKind::Malformed),
        (excessive.as_str(), DiagramErrorKind::BudgetExceeded),
    ] {
        let markdown = fenced(source);
        let result = render_pdf_with_diagnostics(&markdown, &PdfOptions::default()).unwrap();
        let warnings: Vec<_> = result
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                RenderWarning::DiagramFallback {
                    source_excerpt,
                    error,
                } => Some((source_excerpt, error)),
                _ => None,
            })
            .collect();
        assert_eq!(warnings.len(), 1, "{:?}", result.warnings);
        assert_eq!(warnings[0].1.kind, expected);
        assert!(warnings[0].0.chars().count() <= 161);
        let layer =
            verification_text_layer(&parse_markdown(&markdown), &PdfOptions::default()).unwrap();
        assert!(
            layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .all(|run| run.kind != "image")
        );
        let text = layer
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .map(|run| run.text.as_str())
            .collect::<String>();
        assert!(
            text.contains(source.lines().next().unwrap()),
            "source was not retained"
        );
        assert_eq!(
            result.bytes,
            render_pdf_with_diagnostics(&markdown, &PdfOptions::default())
                .unwrap()
                .bytes
        );
    }
}

#[test]
fn supported_nested_figures_keep_clean_pdf_diagnostics() {
    let markdown = "> ```mermaid\n> graph TD\n> A-->B\n> ```\n\n- ```mermaid\n  erDiagram\n  A ||--o{ B : owns\n  ```\n";
    let rendered = render_pdf_with_diagnostics(markdown, &PdfOptions::default()).unwrap();
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| matches!(warning, RenderWarning::DiagramFallback { .. }))
    );
    let layer = verification_text_layer(&parse_markdown(markdown), &PdfOptions::default()).unwrap();
    assert_eq!(
        layer
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .filter(|run| run.kind == "image")
            .count(),
        2
    );
}

#[test]
fn svg_poster_exposes_the_same_refusal_without_emitting_a_partial_figure() {
    use franken_markdown::svg::{SvgOptions, render_svg_with_diagnostics};
    let source = "graph TD\nA-->B\nC[broken";
    let document = parse_markdown(&fenced(source));
    let (bytes, report, warnings) = render_svg_with_diagnostics(&document, &SvgOptions::default());
    assert!(
        warnings
            .iter()
            .any(|warning| warning.code == "diagram_malformed")
    );
    let svg = String::from_utf8(bytes).unwrap();
    assert!(!svg.contains("data:image/svg+xml;base64,"));
    // The poster emits glyph outlines, not literal <text>. Every non-space
    // ASCII character in this source must still produce a positioned glyph.
    let expected_glyphs = source.chars().filter(|ch| !ch.is_whitespace()).count();
    assert_eq!(report.glyphs_missing, 0);
    assert_eq!(report.glyphs_drawn, expected_glyphs);
    assert_eq!(svg.matches("<use ").count(), expected_glyphs);
}

#[test]
fn flow_notice_explains_the_same_refusal_and_keeps_original_source() {
    let code = "graph TD\nA-->B\nC[broken";
    let source = fenced(code);
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    let session = FlowSession::new(
        &source,
        8,
        FlowDisplayLimits::default(),
        FlowLayoutOptions::default(),
        |text, size, role, style| fonts.shape(text, size, role, style),
    )
    .unwrap();
    let display = session.display();
    let visible = display
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Text(run) => Some(run.text.as_str()),
            _ => None,
        })
        .collect::<String>();
    let error = render_diagram_checked(code, "mermaid").unwrap_err();
    assert!(visible.contains("Diagram source fallback:"));
    assert!(visible.contains(error.message));
    assert!(visible.contains("C[broken"));
    assert!(
        !display
            .items()
            .iter()
            .any(|item| matches!(item, DisplayItem::Path(_)))
    );
    assert_eq!(session.source(), source);
}
