use super::*;

#[test]
fn grouped_architecture_keeps_titles_and_native_figures_in_single_and_book_epubs() {
    use franken_markdown::BookInput;
    use franken_markdown::book::BookRenderer;

    let source = concat!(
        "# Architecture\n\n```mermaid\nflowchart TD\n",
        "subgraph Client[Client apps]\nUI[Browser]\nend\n",
        "subgraph Backend[Application]\nAPI[API]\n",
        "subgraph Data[\"Data & storage\"]\nCache[Cache]\nend\n",
        "API --> Cache\nend\nUI -->|request| API\n```\n",
    );
    let document = parse_markdown(source);
    let single = epub::render_epub(&document, &HtmlOptions::default()).unwrap();
    let book = BookRenderer::new(&[BookInput {
        path: "architecture.md".into(),
        source: source.into(),
    }])
    .unwrap()
    .render_epub()
    .unwrap();
    for archive in [single, book] {
        let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        assert_well_formed_xml(&chapter);
        assert!(chapter.contains("class=\"fmd-diagram fmd-flowchart\""));
        assert_eq!(chapter.matches("class=\"fmd-subgraph-box\"").count(), 3);
        for label in [
            "Client apps",
            "Application",
            "Data &amp; storage",
            "Browser",
            "API",
            "Cache",
            "request",
        ] {
            assert!(
                chapter.contains(&format!(">{label}</text>")),
                "missing group content {label}"
            );
        }
        assert!(!chapter.contains("language-mermaid"));
        let manifest = entry_text(&archive, "OEBPS/content.opf");
        assert_well_formed_xml(&manifest);
        assert!(manifest.contains("properties=\"svg\""));
    }
}

#[test]
fn local_group_directions_and_group_endpoints_survive_single_document_and_book_epubs() {
    use franken_markdown::BookInput;
    use franken_markdown::book::BookRenderer;

    let code = concat!(
        "flowchart TD\nsubgraph Pipeline[Local directions]\ndirection LR\n",
        "A[Author] --> B[Publish]\n",
        "subgraph Review\ndirection BT\nC[Check] --> D[Approve]\nend\n",
        "B -->|review| Review\nend\nStart --> Pipeline --> Finish\n",
    );
    let source = format!("# Workflow\n\n```mermaid\n{code}```\n");
    let diagram = franken_markdown::render_diagram_svg(code, "mermaid").unwrap();
    let single = epub::render_epub(&parse_markdown(&source), &HtmlOptions::default()).unwrap();
    let book = BookRenderer::new(&[BookInput {
        path: "workflow.md".into(),
        source,
    }])
    .unwrap()
    .render_epub()
    .unwrap();
    for archive in [single, book] {
        let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        assert_well_formed_xml(&chapter);
        assert!(chapter.contains(&diagram));
        assert!(!chapter.contains("language-mermaid"));
        assert!(entry_text(&archive, "OEBPS/content.opf").contains("properties=\"svg\""));
    }
}

#[test]
fn class_and_direct_paint_survive_single_document_and_book_epubs() {
    use franken_markdown::BookInput;
    use franken_markdown::book::BookRenderer;

    let code = concat!(
        "flowchart LR\nsubgraph G[Publication]\n",
        "A[Author]:::ready --> B([Publish])\nend\n",
        "classDef ready fill:#cfc,stroke:#080,color:#123\n",
        "style B fill:#fff,stroke:blue,stroke-dasharray:5 2\n",
        "style G fill:#eef,stroke:#336\n",
    );
    let source = format!("# Workflow\n\n```mermaid\n{code}```\n");
    let diagram = franken_markdown::render_diagram_svg(code, "mermaid").unwrap();
    assert!(diagram.contains("style=\"fill:#ccffcc;stroke:#008800\""));
    assert!(diagram.contains("style=\"fill:#112233\""));
    let single = epub::render_epub(&parse_markdown(&source), &HtmlOptions::default()).unwrap();
    let book = BookRenderer::new(&[BookInput {
        path: "workflow.md".into(),
        source,
    }])
    .unwrap()
    .render_epub()
    .unwrap();
    for archive in [single, book] {
        let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        assert_well_formed_xml(&chapter);
        assert!(chapter.contains(&diagram));
        assert!(!chapter.contains("language-mermaid"));
        assert!(entry_text(&archive, "OEBPS/content.opf").contains("properties=\"svg\""));
    }
}
