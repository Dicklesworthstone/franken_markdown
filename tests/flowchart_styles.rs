//! Styles are resolved graph data, never arbitrary CSS or new graph members.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::render_diagram_svg;

fn render(source: &str) -> String {
    render_diagram_svg(source, "mermaid").unwrap()
}

fn label<'a>(svg: &'a str, text: &str) -> &'a str {
    svg.lines()
        .find(|line| line.starts_with("<text ") && line.ends_with(&format!(">{text}</text>")))
        .unwrap()
}

fn shape<'a>(svg: &'a str, text: &str) -> &'a str {
    let wanted = label(svg, text);
    let mut previous = "";
    for line in svg.lines() {
        if line == wanted {
            return previous;
        }
        previous = line;
    }
    panic!("missing shape for {text}")
}

#[test]
fn forward_class_and_style_references_preserve_nodes_and_apply_property_precedence() {
    let svg = render(concat!(
        "flowchart TD\nclass A,B warm\nstyle B fill:#00f,color:white\n",
        "A[Alpha] --> B[Beta] --> C[Gamma]\n",
        "classDef warm fill:#FFAA00,stroke:#333,stroke-width:3px\n",
    ));
    assert_eq!(svg.matches("class=\"fmd-node-text\"").count(), 3);
    assert_eq!(svg.matches("class=\"fmd-edge-path\"").count(), 2);
    assert!(shape(&svg, "Alpha").contains("style=\"fill:#ffaa00;stroke:#333333;stroke-width:3\""));
    assert!(shape(&svg, "Beta").contains("style=\"fill:#0000ff;stroke:#333333;stroke-width:3\""));
    assert!(label(&svg, "Beta").contains("style=\"fill:#ffffff\""));
    assert!(!shape(&svg, "Gamma").contains("style="));
    assert!(!svg.contains("classDef"));
}

#[test]
fn inline_classes_attach_to_existing_bare_nodes_and_every_grouped_edge_operand() {
    let source = concat!(
        "flowchart LR\nA[One] --> B(Two)\n",
        "A:::red --> C((Three)):::blue & D{Four}:::red\nB:::blue\n",
        "classDef red,blue stroke:#123,stroke-width:2px\n",
        "classDef red fill:red\nclassDef blue fill:blue\n",
    );
    let svg = render(source);
    for text in ["One", "Four"] {
        assert!(shape(&svg, text).contains("style=\"fill:#ff0000;stroke:#112233;stroke-width:2\""));
    }
    for text in ["Two", "Three"] {
        assert!(shape(&svg, text).contains("style=\"fill:#0000ff;stroke:#112233;stroke-width:2\""));
    }
    assert_eq!(svg.matches("class=\"fmd-edge-path\"").count(), 3);
    assert_eq!(svg, render(source));
}

#[test]
fn default_named_and_direct_styles_have_distinct_deterministic_precedence() {
    let source = concat!(
        "flowchart TD\nstyle A fill:green\nclass A red,blue\n",
        "A[One] --> B[Two] --> C[Three] --> D[Four]:::red\n",
        "classDef default fill:#aaa,stroke:#123\n",
        "classDef red fill:red\nclassDef blue fill:blue,color:white\n",
        "classDef blue stroke:#456\nstyle C fill:#ff0\n",
    );
    let svg = render(source);
    assert!(shape(&svg, "One").contains("style=\"fill:#008000;stroke:#445566\""));
    assert!(label(&svg, "One").contains("style=\"fill:#ffffff\""));
    assert!(shape(&svg, "Two").contains("style=\"fill:#aaaaaa;stroke:#112233\""));
    assert!(shape(&svg, "Three").contains("style=\"fill:#ffff00;stroke:#112233\""));
    assert!(shape(&svg, "Four").contains("style=\"fill:#ff0000\""));
    assert!(!shape(&svg, "Four").contains("stroke:#112233"));
    let plain = render("flowchart TD\nA[One] --> B[Two] --> C[Three] --> D[Four]\n");
    assert_eq!(
        svg.lines().next(),
        plain.lines().next(),
        "styles must not change layout"
    );
}

#[test]
fn subgraph_boxes_titles_and_nested_nodes_use_the_same_resolved_styles() {
    let source = concat!(
        "flowchart LR\nclass G palette\nstyle A fill:none,stroke:blue,stroke-width:2\n",
        "subgraph G[Cluster]\nA[Inside] --> B[Partner]\nend\nOutside[Outside]\n",
        "classDef palette fill:#cfc,stroke:#080,color:#123,stroke-dasharray:5\\,2\n",
    );
    let svg = render(source);
    assert!(shape(&svg, "Cluster").contains("data-subgraph-id=\"G\""));
    assert!(
        shape(&svg, "Cluster")
            .contains("style=\"fill:#ccffcc;stroke:#008800;stroke-dasharray:5 2\"")
    );
    assert!(label(&svg, "Cluster").contains("style=\"fill:#112233\""));
    assert!(shape(&svg, "Inside").contains("style=\"fill:none;stroke:#0000ff;stroke-width:2\""));
    assert!(!shape(&svg, "Outside").contains("style="));
    assert_eq!(svg.matches("data-node-id=").count(), 3);
    assert_eq!(svg.matches("data-subgraph-id=").count(), 1);
}

#[test]
fn style_declarations_inside_groups_do_not_claim_or_create_members() {
    let plain =
        "flowchart TD\nsubgraph G[Inside]\nA[Member]\nend\nB[Outside] --> C[Also outside]\n";
    let source = plain.replace("A[Member]\n", "A[Member]\nstyle B fill:red\nclass C blue\n")
        + "classDef blue fill:blue\n";
    let svg = render(&source);
    assert!(shape(&svg, "Outside").contains("style=\"fill:#ff0000\""));
    assert!(shape(&svg, "Also outside").contains("style=\"fill:#0000ff\""));
    assert_eq!(
        svg.replace(" style=\"fill:#ff0000\"", "")
            .replace(" style=\"fill:#0000ff\"", ""),
        render(plain),
        "style statements must not change group ownership or geometry"
    );
    assert!(
        render_diagram_svg(
            "flowchart TD\nsubgraph Empty\nstyle A fill:red\nend\nA\n",
            "mermaid",
        )
        .is_none(),
        "a style reference cannot populate an otherwise empty group"
    );
}

#[test]
fn supported_stroke_values_are_canonical_and_zero_width_removes_only_the_border() {
    let svg = render(concat!(
        "graph TD\nA[Painted] --> B[Hollow]\n",
        "style A fill:orange,stroke:red,stroke-width:0px\n",
        "style B fill:transparent,stroke:rebeccapurple,stroke-width:.5px,stroke-dasharray:5 0 2\n",
    ));
    assert!(shape(&svg, "Painted").contains("style=\"fill:#ffa500;stroke:none;stroke-width:0\""));
    assert!(
        shape(&svg, "Hollow")
            .contains("style=\"fill:none;stroke:#663399;stroke-width:0.5;stroke-dasharray:5 0 2\"")
    );
    assert!(
        render("flowchart TD\nA; style A stroke-width:8,stroke-dasharray:none")
            .contains("stroke-width:8")
    );
}

#[test]
fn unknown_references_and_unsupported_css_retain_the_complete_source() {
    for suffix in [
        "class Missing good\nclassDef good fill:red",
        "style Missing fill:red",
        "class A missing",
        "A:::missing",
        "classDef bad fill:blue,\nclass A bad",
        "classDef bad fill:url(https://example.com/image.svg)\nclass A bad",
        "classDef bad fill:var(--secret)\nclass A bad",
        "classDef bad fill:#ff000080\nclass A bad",
        "classDef bad fill:red!important\nclass A bad",
        "style A filter:blur(2px)",
        "style A font-family:External",
        "style A font-size:24px",
        "style A font-weight:bold",
        "style A color:none",
        "style A stroke-width:9",
        "style A stroke-width:-1",
        "style A stroke-width:NaN",
        "style A stroke-dasharray:0 0",
        "style A stroke-dasharray:5 -2",
        "style A stroke-dasharray:129 2",
        "style A stroke-dasharray:1 2 3 4 5 6 7 8 9",
        "style A stroke-dasharray:5\\,\\,2",
        "style A fill:#fff\\;stroke:red",
        "style A fill:none,stroke:none",
        "style A fill:none,stroke-width:0",
        "style A fill:red\" onload=\"alert(1)",
    ] {
        let source = format!("flowchart TD\nA[Keep all source]-->B\n{suffix}\n");
        assert!(
            render_diagram_svg(&source, "mermaid").is_none(),
            "accepted {suffix}"
        );
    }
}

#[test]
fn style_words_in_labels_are_literal_and_unused_valid_definitions_are_harmless() {
    let plain =
        "flowchart TD\nA[\"classDef red fill:red; class A red; style A fill:red :::\"] --> B\n";
    let svg = render(plain);
    assert!(svg.contains("classDef red fill:red; class A red; style A fill:red :::</text>"));
    assert_eq!(svg, render(&format!("{plain}classDef unused fill:blue\n")));
    assert_eq!(svg, render(&plain.replace('\n', "\r\n")));
}

#[test]
fn class_count_and_expanded_assignment_limits_are_enforced() {
    let mut classes = String::from("flowchart TD\nA\n");
    for index in 0..64 {
        classes.push_str(&format!("classDef C{index} fill:red\n"));
    }
    assert!(render_diagram_svg(&classes, "mermaid").is_some());
    classes.push_str("classDef C64 fill:blue\n");
    assert!(render_diagram_svg(&classes, "mermaid").is_none());

    let mut assignments = String::from("flowchart TD\nA\nclassDef good fill:red\n");
    assignments.push_str(&"class A good\n".repeat(1023));
    assert!(render_diagram_svg(&assignments, "mermaid").is_some());
    assignments.push_str("class A good\n");
    assert!(render_diagram_svg(&assignments, "mermaid").is_none());

    let too_long = format!(
        "flowchart TD\nA\nstyle A {}fill:red",
        "fill:red,".repeat(228)
    );
    assert!(render_diagram_svg(&too_long, "mermaid").is_none());
}
