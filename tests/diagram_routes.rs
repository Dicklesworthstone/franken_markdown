//! Typed diagram routing preserves whole-input refusals and source ownership.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::diagrams::{
    DiagramErrorKind, DiagramProviderFailure, DiagramRenderer, figure_svg_with_alt,
    render_diagram_checked, render_diagram_fallback, render_diagram_svg,
};

#[test]
fn successful_results_name_the_actual_renderer_and_preserve_legacy_bytes() {
    for source in [
        "flowchart LR\nsubgraph local[Local]\nA[Start]-->B[Done]\nend\nB-->C[Outside]",
        "classDiagram\nclass Person {\n+String name\n+save()\n}\nPerson --> Record : writes",
        "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nint id PK\n}",
        "sequenceDiagram\nAlice->>Bob: Hello",
        "pie\n\"Dogs\": 7\n\"Cats\": 3",
    ] {
        let output = render_diagram_checked(source, "mermaid").unwrap();
        assert_eq!(output.renderer, DiagramRenderer::InTree);
        assert_eq!(output.renderer.as_str(), "franken_markdown");
        assert_eq!(output.fallback, None);
        assert_eq!(
            Some(output.svg.clone()),
            render_diagram_svg(source, "mermaid")
        );
        assert_eq!(
            Some((output.svg.clone(), output.alternative_text.clone())),
            figure_svg_with_alt(source, "mermaid")
        );
        assert_eq!(output, render_diagram_checked(source, "mermaid").unwrap());
    }
}

#[test]
fn provider_absence_and_unsupported_syntax_are_distinct_permitted_routes() {
    let source = "graph TD\nA[Start]-->B[Done]";
    let direct = render_diagram_checked(source, "mermaid").unwrap();
    for reason in [
        DiagramProviderFailure::Unavailable,
        DiagramProviderFailure::Unsupported,
    ] {
        let fallback = render_diagram_fallback(source, "mermaid", reason).unwrap();
        assert_eq!(fallback.svg, direct.svg);
        assert_eq!(fallback.renderer, DiagramRenderer::InTree);
        assert_eq!(fallback.fallback, Some(reason));
    }
    assert_ne!(
        DiagramProviderFailure::Unavailable.as_str(),
        DiagramProviderFailure::Unsupported.as_str()
    );
}

#[test]
fn provider_security_budget_and_invalid_input_refusals_never_trigger_native_rendering() {
    // This source demonstrably succeeds in the native compiler. Each upstream
    // refusal must still stop routing before that more permissive result.
    let source = "graph TD\nA-->B";
    assert!(render_diagram_checked(source, "mermaid").is_ok());
    for (reason, expected) in [
        (
            DiagramProviderFailure::Malformed,
            DiagramErrorKind::Malformed,
        ),
        (
            DiagramProviderFailure::Unauthorized,
            DiagramErrorKind::Unauthorized,
        ),
        (
            DiagramProviderFailure::BudgetExceeded,
            DiagramErrorKind::BudgetExceeded,
        ),
    ] {
        for input in [source, "not even a recognized diagram"] {
            let error = render_diagram_fallback(input, "mermaid", reason).unwrap_err();
            assert_eq!(error.kind, expected);
            assert!(error.message.contains("preferred diagram provider"));
            assert!(error.message.contains("fallback is forbidden"));
        }
    }
}

#[test]
fn known_unsupported_constructs_remain_distinct_from_malformed_source() {
    for source in [
        "mindmap\n  root",
        "flowchart TD\nA[[subroutine]]",
        "flowchart TD\nA-->B\nclick A href \"https://example.org\"",
        "classDiagram\nnamespace Space {\nclass A\n}",
        "erDiagram\nA\nstyle A fill:red",
        "%%{init: {}}%%\nflowchart LR\nA-->B",
    ] {
        let error = render_diagram_checked(source, "mermaid").unwrap_err();
        assert_eq!(
            error.kind,
            DiagramErrorKind::Unsupported,
            "{source}: {error}"
        );
        assert!(render_diagram_svg(source, "mermaid").is_none());
    }
    for source in [
        "graph TD\nA[unterminated",
        "graph TD\nsubgraph G\nA-->B",
        "classDiagram\nclass A {\n+bad(",
        "classDiagram\nA -->",
        "erDiagram\nA ||--o{ B",
        "erDiagram\nA {\nint",
        "graph TD\nA[bad\u{0001}control]",
    ] {
        let error = render_diagram_checked(source, "mermaid").unwrap_err();
        assert_eq!(error.kind, DiagramErrorKind::Malformed, "{source}: {error}");
        assert!(render_diagram_svg(source, "mermaid").is_none());
    }
}

#[test]
fn raw_source_and_language_limits_cannot_be_bypassed_by_trimming() {
    for source in [
        format!("{}graph TD\nA-->B", " ".repeat(64 * 1024)),
        format!("graph TD\nA-->B{}", "\n".repeat(64 * 1024)),
    ] {
        let error = render_diagram_checked(&source, "mermaid").unwrap_err();
        assert_eq!(error.kind, DiagramErrorKind::BudgetExceeded);
        assert_eq!(error.code(), "diagram_budget_exceeded");
        assert!(render_diagram_svg(&source, "mermaid").is_none());
    }
    let language = "x".repeat(129);
    let error = render_diagram_checked("graph TD\nA-->B", &language).unwrap_err();
    assert_eq!(error.kind, DiagramErrorKind::BudgetExceeded);
    assert!(error.message.contains("language"));
}

fn assert_limit(source: &str, detail: &str) {
    let error = render_diagram_checked(source, "mermaid").unwrap_err();
    assert_eq!(error.kind, DiagramErrorKind::BudgetExceeded, "{error:?}");
    assert!(error.message.contains(detail), "{detail}: {error}");
    assert!(render_diagram_svg(source, "mermaid").is_none());
}

#[test]
fn flowchart_graph_style_and_text_budgets_keep_their_refusal_reason() {
    let nodes = (0..257).map(|i| format!("A{i}\n")).collect::<String>();
    assert_limit(&format!("flowchart TD\n{nodes}"), "256 node");
    assert_limit(
        &format!("graph TD\n{}", "A-->B\n".repeat(1025)),
        "1024 edge",
    );
    let groups = (0..17)
        .map(|i| format!("subgraph G{i}\n"))
        .collect::<String>();
    assert_limit(
        &format!("graph TD\n{groups}A\n{}", "end\n".repeat(17)),
        "16 nested",
    );
    let styles = (0..65)
        .map(|i| format!("classDef C{i} fill:red\n"))
        .collect::<String>();
    assert_limit(&format!("graph TD\nA\n{styles}"), "64 style-class");
    assert_limit(
        &format!(
            "graph TD\nA\nclassDef C fill:red\n{}",
            "class A C\n".repeat(1024)
        ),
        "1024 style-assignment",
    );
    assert_limit(&format!("graph TD\n{}", "A".repeat(129)), "128 byte");
    assert_limit(&format!("graph TD\nA[{}]", "x".repeat(513)), "512 byte");
}

#[test]
fn class_graph_member_and_generic_budgets_are_explicit() {
    let classes = (0..257)
        .map(|i| format!("class A{i}\n"))
        .collect::<String>();
    assert_limit(&format!("classDiagram\n{classes}"), "256 class");
    assert_limit(
        &format!("classDiagram\n{}", "A --> B\n".repeat(1025)),
        "1024 relationship",
    );
    assert_limit(
        &format!("classDiagram\nclass A {{\n{}}}", "+field\n".repeat(65)),
        "64 member",
    );
    assert_limit(
        &format!("classDiagram\nclass {}", "A".repeat(129)),
        "128 byte",
    );
    assert_limit(
        &format!("classDiagram\nclass A{}{}", "~T".repeat(17), "~".repeat(17)),
        "16 nesting",
    );
}

#[test]
fn entity_graph_and_attribute_budgets_are_explicit() {
    let entities = (0..257).map(|i| format!("A{i}\n")).collect::<String>();
    assert_limit(&format!("erDiagram\n{entities}"), "256 entity");
    assert_limit(
        &format!("erDiagram\n{}", "A ||--o{ B : owns\n".repeat(1025)),
        "1024 relationship",
    );
    assert_limit(
        &format!("erDiagram\nA {{\n{}}}", "int id\n".repeat(129)),
        "128 attribute",
    );
    assert_limit(&format!("erDiagram\n{}", "A".repeat(129)), "byte limit");
    assert_limit(
        &format!("erDiagram\nA[\"{}\"]", "x".repeat(513)),
        "byte limit",
    );
}

#[test]
fn legacy_refusals_are_conservative_and_never_falsely_claim_unsupported_syntax() {
    let error = render_diagram_checked("pie\n\"Cats\" : -1", "mermaid").unwrap_err();
    assert_eq!(error.kind, DiagramErrorKind::Unclassified);
    assert_eq!(error.code(), "diagram_refused");
}

#[test]
fn allowed_provider_fallback_still_obeys_native_admission() {
    for reason in [
        DiagramProviderFailure::Unavailable,
        DiagramProviderFailure::Unsupported,
    ] {
        assert_eq!(
            render_diagram_fallback("flowchart TD\nA[broken", "mermaid", reason)
                .unwrap_err()
                .kind,
            DiagramErrorKind::Malformed
        );
        let source = format!("flowchart TD\n{}", "A-->B\n".repeat(1025));
        assert_eq!(
            render_diagram_fallback(&source, "mermaid", reason)
                .unwrap_err()
                .kind,
            DiagramErrorKind::BudgetExceeded
        );
    }
}
