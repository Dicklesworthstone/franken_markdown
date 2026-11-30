//! Gantt figures must survive the actual publication and shaped Flow adapters.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::dep_invalidation::FlowSession;
use franken_markdown::display::{AccessibleReadingRole, DisplayItem};
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::pdf::verification_text_layer;
use franken_markdown::svg::{SvgOptions, render_svg_with_diagnostics};
use franken_markdown::{
    FontFamily, HtmlOptions, PdfOptions, parse_markdown, render_html, render_pdf,
    render_pdf_with_diagnostics,
};

const SCHEDULE: &str = concat!(
    "gantt\ntitle Publication schedule\ndateFormat YYYY-MM-DD\ntodayMarker off\n",
    "excludes weekends,2026-01-12\nincludes 2026-01-10\n",
    "section Prepare\nResearch :done, research, 2026-01-01, 3d\n",
    "Design :active, design, after research, 2d\n",
    "section Deliver\nBuild :crit, build, after design, 1w\n",
    "Ship :milestone, after build, 0d\n",
);

fn markdown(code: &str, language: &str) -> String {
    format!("# Schedule\n\n```{language}\n{code}```\n")
}

#[test]
fn gantt_charts_reach_html_pdf_and_svg_as_complete_figures() {
    for language in ["mermaid", "gantt"] {
        let source = markdown(SCHEDULE, language);
        let doc = parse_markdown(&source);
        let html = render_html(&source, &HtmlOptions::default()).unwrap();
        assert!(html.contains("class=\"fmd-diagram fmd-gantt\""));
        assert!(!html.contains("<script"));
        assert!(!html.contains("language-mermaid"));
        assert!(!html.contains("language-gantt"));
        for text in ["Prepare", "Deliver", "Research", "Design", "Build", "Ship"] {
            assert!(html.contains(&format!(">{text}</text>")), "{text}");
        }
        assert!(html.contains(
            "data-start=\"2026-01-08\" data-end=\"2026-01-19\" data-render-end=\"2026-01-17\""
        ));
        assert!(html.contains("class=\"fmd-gantt-excluded\""));
        assert!(html.contains("Next start: 2026-01-19</text>"));
        let options = PdfOptions::default();
        let output = render_pdf_with_diagnostics(&source, &options).unwrap();
        assert!(output.warnings.is_empty(), "{:?}", output.warnings);
        assert_eq!(output.bytes, render_pdf(&source, &options).unwrap());
        let raw = String::from_utf8_lossy(&output.bytes);
        assert_eq!(raw.matches("/S /Figure").count(), 1);
        assert!(raw.contains("/Alt (Gantt chart)"));
        let streams = pdf_content::page_content_streams(&output.bytes);
        let text_operations = streams
            .iter()
            .flat_map(|page| pdf_content::operations(page))
            .filter(|op| matches!(op.operator, "TJ" | "Tj"))
            .count();
        assert!(
            text_operations > 12,
            "visible task labels and dates must paint"
        );
        let layer = verification_text_layer(&doc, &options).unwrap();
        assert_eq!(
            layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .filter(|run| run.kind == "image")
                .count(),
            1
        );
        let (poster, _, warnings) = render_svg_with_diagnostics(&doc, &SvgOptions::default());
        assert!(warnings.is_empty(), "{warnings:?}");
        let poster = String::from_utf8(poster).unwrap();
        assert!(poster.contains("data:image/svg+xml;base64,"));
        assert!(poster.contains("aria-label=\"Gantt chart\""));
    }
}

#[test]
fn flow_paints_shaped_tasks_and_keeps_one_complete_source_transcript() {
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    for language in ["gantt", "mermaid"] {
        let source = markdown(SCHEDULE, language);
        for width in [180.0, 640.0] {
            let state = FlowSession::new(
                &source,
                8,
                FlowDisplayLimits::default(),
                FlowLayoutOptions {
                    viewport_width: width,
                    ..FlowLayoutOptions::default()
                },
                |text, size, role, style| fonts.shape(text, size, role, style),
            )
            .unwrap();
            let display = state.display();
            let diagrams = display
                .reading_order()
                .iter()
                .filter(|node| node.role == AccessibleReadingRole::Diagram)
                .collect::<Vec<_>>();
            assert_eq!(diagrams.len(), 1);
            let diagram = diagrams[0];
            assert_eq!(diagram.text, SCHEDULE);
            assert!(diagram.children.is_empty());
            assert!(
                diagram
                    .source_span
                    .slice(&source)
                    .unwrap()
                    .contains(SCHEDULE)
            );
            assert!(diagram.bounds.x >= -0.01 && diagram.bounds.right() <= width + 0.01);
            for expected in [
                "Prepare",
                "Deliver",
                "Research",
                "Design",
                "Build",
                "Ship",
                "Shaded: excluded dates",
                "Next start: 2026-01-19",
            ] {
                let text = display
                    .items()
                    .iter()
                    .find_map(|item| match item {
                        DisplayItem::Text(text) if text.text == expected => Some(text),
                        _ => None,
                    })
                    .expect("every task and section must be visibly shaped");
                let run = text.font_run.as_ref().unwrap();
                assert_eq!(run.logical_text, expected);
                assert!(run.glyphs.iter().all(|glyph| glyph.glyph_id != 0));
                assert!(text.bounds.x >= diagram.bounds.x - 0.02);
                assert!(text.bounds.right() <= diagram.bounds.right() + 0.02);
                assert!(text.bounds.y >= diagram.bounds.y - 0.02);
                assert!(text.bounds.bottom() <= diagram.bounds.bottom() + 0.02);
            }
            assert!(state.pending_assets().is_empty());
        }
    }
}

#[test]
fn unsupported_calendars_and_cycles_keep_the_entire_code_block() {
    for code in [
        SCHEDULE.replace(
            "dateFormat YYYY-MM-DD",
            "dateFormat YYYY-MM-DD\nexcludes weekdays",
        ),
        "gantt\nFirst :a, after b, 1d\nSecond :b, after a, 2d\n".to_owned(),
    ] {
        let source = markdown(&code, "gantt");
        let html = render_html(&source, &HtmlOptions::default()).unwrap();
        assert!(!html.contains("class=\"fmd-diagram fmd-gantt\""));
        assert!(html.contains("language-gantt"));
        let layer =
            verification_text_layer(&parse_markdown(&source), &PdfOptions::default()).unwrap();
        let runs = layer
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .collect::<Vec<_>>();
        assert!(runs.iter().all(|run| run.kind != "image"));
        assert!(runs.iter().any(|run| run.text.contains("gantt")));
        assert!(
            runs.iter()
                .any(|run| run.text.contains("Ship") || run.text.contains("Second"))
        );
    }
}
