//! Styled diagrams retain their authored paint through native publication paths.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::dep_invalidation::FlowSession;
use franken_markdown::display::{AccessibleReadingRole, DisplayItem};
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::{
    FontFamily, HtmlOptions, PdfOptions, parse_markdown, render_diagram_svg, render_html,
    render_pdf,
};

fn fixtures() -> [String; 2] {
    let nodes = "A[Red]:::paint --> B((Hollow))\nB --> C([Borderless])\n";
    let styles = concat!(
        "classDef paint fill:red,stroke:blue,color:#0f0,stroke-width:3px,stroke-dasharray:6\\,4\n",
        "style B fill:none,stroke:blue,stroke-width:2px\n",
        "style C fill:yellow,stroke-width:0\n",
    );
    [
        format!("flowchart TD\n{nodes}{styles}"),
        format!(
            "flowchart TD\nsubgraph G[Palette]\n{nodes}end\n{styles}\n\
             style G fill:#cfc,stroke:#080,color:#123\n"
        ),
    ]
}

#[test]
fn named_and_direct_styles_reach_native_flow_paths_and_label_ink() {
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    for code in fixtures() {
        let markdown = format!("```mermaid\n{code}```\n");
        let session = FlowSession::new(
            &markdown,
            8,
            FlowDisplayLimits::default(),
            FlowLayoutOptions {
                viewport_width: 800.0,
                ..FlowLayoutOptions::default()
            },
            |text, size, role, style| fonts.shape(text, size, role, style),
        )
        .unwrap();
        assert!(session.pending_assets().is_empty());
        let display = session.display();
        let diagrams: Vec<_> = display
            .reading_order()
            .iter()
            .filter(|node| node.role == AccessibleReadingRole::Diagram)
            .collect();
        assert_eq!(diagrams.len(), 1);
        assert_eq!(diagrams[0].text, code);
        let paths: Vec<_> = display
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Path(path) => Some(path),
                _ => None,
            })
            .collect();
        assert!(paths.iter().all(|path| path.is_valid()));
        let red = paths
            .iter()
            .find(|path| path.fill == Some([1.0, 0.0, 0.0, 1.0]))
            .expect("class fill must override the default SVG theme");
        let stroke = red.stroke.as_ref().unwrap();
        assert_eq!(stroke.color, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(stroke.dash.len(), 2);
        assert!((stroke.dash[0] / stroke.dash[1] - 1.5).abs() < 0.001);
        assert!((stroke.dash[0] / stroke.width - 2.0).abs() < 0.001);
        assert!(paths.iter().any(|path| {
            path.fill.is_none()
                && path
                    .stroke
                    .as_ref()
                    .is_some_and(|stroke| stroke.color == [0.0, 0.0, 1.0, 1.0])
        }));
        assert!(
            paths
                .iter()
                .any(|path| { path.fill == Some([1.0, 1.0, 0.0, 1.0]) && path.stroke.is_none() })
        );
        let labels: Vec<_> = display
            .items()
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        assert!(
            labels
                .iter()
                .any(|label| { label.text == "Red" && label.fill == Some([0.0, 1.0, 0.0, 1.0]) })
        );
        assert!(
            labels
                .iter()
                .all(|label| !label.text.contains("Diagram source fallback"))
        );
        if code.contains("subgraph") {
            assert!(labels.iter().any(|label| {
                label.text == "Palette"
                    && label.fill == Some([17.0 / 255.0, 34.0 / 255.0, 51.0 / 255.0, 1.0])
            }));
        }
    }
}

#[test]
fn styled_flowcharts_publish_as_figures_in_html_pdf_and_svg() {
    for code in fixtures() {
        let markdown = format!("```mermaid\n{code}```\n");
        let diagram = render_diagram_svg(&code, "mermaid").unwrap();
        let html = render_html(&markdown, &HtmlOptions::default()).unwrap();
        assert!(html.contains(&diagram));
        assert!(!html.contains("language-mermaid"));

        let options = PdfOptions::default();
        let pdf = render_pdf(&markdown, &options).unwrap();
        assert_eq!(pdf, render_pdf(&markdown, &options).unwrap());
        let raw = String::from_utf8_lossy(&pdf);
        assert_eq!(raw.matches("/S /Figure").count(), 1);
        assert!(
            !raw.contains("/Subtype /Image"),
            "diagram must remain vector"
        );
        let document = parse_markdown(&markdown);
        let layer = franken_markdown::pdf::verification_text_layer(&document, &options).unwrap();
        assert_eq!(
            layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .filter(|run| run.kind == "image")
                .count(),
            1
        );
        let (poster, _, warnings) =
            franken_markdown::svg::render_svg_with_diagnostics(&document, &Default::default());
        assert!(warnings.is_empty(), "{warnings:?}");
        let poster = String::from_utf8(poster).unwrap();
        assert!(poster.contains(&franken_markdown::html::base64_encode(diagram.as_bytes())));
    }
}
