//! Actual single-document and book EPUB publication of calendar schedules.
use super::{assert_well_formed_xml, entry_text};
use franken_markdown::book::BookRenderer;
use franken_markdown::{BookInput, HtmlOptions, epub, parse_markdown, render_diagram_svg};

#[test]
fn gantt_schedules_publish_as_complete_declared_svg_in_single_and_book_epubs() {
    let code = "gantt\ntitle Plan & deliver\nexcludes weekends\nincludes 2026-01-03\nsection Build\nResearch :r, 2026-01-01, 3d\nRelease :milestone, after r, 0d\n";
    for language in ["mermaid", "gantt"] {
        let source = format!("# Schedule\n\n```{language}\n{code}```\n");
        let svg = render_diagram_svg(code, language).unwrap();
        let single = epub::render_epub(&parse_markdown(&source), &HtmlOptions::default()).unwrap();
        let book = BookRenderer::new(&[BookInput {
            path: "schedule.md".into(),
            source,
        }])
        .unwrap()
        .render_epub()
        .unwrap();
        for archive in [single, book] {
            let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
            assert_well_formed_xml(&chapter);
            assert!(chapter.contains(&svg));
            assert!(chapter.contains("<title>Plan &amp; deliver</title>"));
            assert!(chapter.contains("class=\"fmd-gantt-excluded\""));
            assert!(chapter.contains(
                "data-start=\"2026-01-01\" data-end=\"2026-01-05\" data-render-end=\"2026-01-04\""
            ));
            assert!(!chapter.contains("language-gantt"));
            assert!(!chapter.contains("language-mermaid"));
            assert!(!chapter.contains("<script"));
            let manifest = entry_text(&archive, "OEBPS/content.opf");
            assert_well_formed_xml(&manifest);
            assert!(manifest.contains("properties=\"svg\""));
        }
    }
}

#[test]
fn gantt_calendar_features_outside_the_subset_keep_all_authored_source() {
    let source =
        "# Calendar\n\n```gantt\ngantt\nexcludes weekdays\nFirst :2026-01-01, 3d\nLast :2d\n```\n";
    let archive = epub::render_epub(&parse_markdown(source), &HtmlOptions::default()).unwrap();
    let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&chapter);
    assert!(chapter.contains("language-gantt"));
    assert!(!chapter.contains("fmd-gantt"));
    for line in ["excludes weekdays", "First :2026-01-01, 3d", "Last :2d"] {
        assert!(chapter.contains(line));
    }
    assert!(!entry_text(&archive, "OEBPS/content.opf").contains("properties=\"svg\""));
}
