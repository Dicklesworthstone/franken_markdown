//! Browser full-search binding against the actual parser, indexer and HTML
//! emitter. No generated JavaScript or renderer double is involved here.
#![cfg(feature = "wasm-bindgen")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::wasm_abi::{search_index, search_index_full, search_index_profiled};
use franken_markdown::{HtmlOptions, render_html};

#[test]
fn full_binding_exposes_reader_content_omitted_by_legacy_search() {
    let source = concat!(
        "# Guide\n\nordinarybody\n\n",
        "```rust\ncodeneedle();\n```\n\n",
        "| Col |\n| --- |\n| tableneedle |\n\n",
        "Term\n: definitionneedle\n\n",
        "$$mathneedle^2$$\n\n",
        // A comment is the inert part: the safe renderer shows an unsupported
        // element such as <script> as literal text, which search then indexes.
        "<div><p>htmlneedle</p><!-- hiddenneedle --></div>\n\n",
        "Body[^a].\n\n[^a]: noteneedle.\n\n[^unused]: unusedneedle.\n",
    );
    let legacy = search_index(source);
    let full = search_index_full(source, None).unwrap();
    assert!(full.contains("\"schema\":\"fmd-search-index-v1\""));
    assert!(full.ends_with(",\"fullContent\":true}"), "{full}");
    for needle in [
        "codeneedle",
        "tableneedle",
        "definitionneedle",
        "mathneedle",
        "htmlneedle",
        "noteneedle",
    ] {
        assert!(
            !legacy.contains(needle),
            "legacy unexpectedly indexes {needle}"
        );
        assert!(full.contains(needle), "full index missed {needle}: {full}");
    }
    for hidden in ["hiddenneedle", "unusedneedle", "pagebreak"] {
        assert!(
            !full.contains(hidden),
            "inert content leaked into search: {full}"
        );
    }
    assert!(full.contains("\"anchor\":\"guide\""));
    assert!(!legacy.contains("\"fullContent\""));
}

#[test]
fn browser_note_targets_match_actual_published_collision_ids() {
    let source = concat!(
        "# fn-a\n\nBody[^a] and [^a-2].\n\n",
        "[^a]: First needle.\n\n[^a-2]: Second needle.\n",
    );
    let full = search_index_full(source, None).unwrap();
    let html = render_html(source, &HtmlOptions::default()).unwrap();
    for (text, anchor) in [("First needle.", "fn-a-3"), ("Second needle.", "fn-a-2")] {
        assert!(
            full.contains(&format!("\"anchor\":\"{anchor}\",\"text\":\"{text}\"")),
            "{full}"
        );
        assert!(
            html.contains(&format!("<li id=\"{anchor}\">")),
            "search target does not exist in published HTML: {html}"
        );
    }
}

#[test]
fn browser_full_search_respects_both_authoring_grammars() {
    let source = "## Shared\n\n*Term\n: café*\n";
    let commonmark = search_index_full(source, Some("commonmark-gfm".into())).unwrap();
    let plus = search_index_full(source, Some("gfm-plus".into())).unwrap();
    assert!(
        commonmark.contains("\"text\":\"Term : café\""),
        "{commonmark}"
    );
    assert!(commonmark.ends_with(",\"fullContent\":true,\"profile\":\"commonmark-gfm\"}"));
    assert!(plus.ends_with(",\"fullContent\":true,\"profile\":\"gfm-plus\"}"));
    assert!(
        plus.contains("café"),
        "full search must include the definition: {plus}"
    );
    assert!(
        !search_index_profiled(source, Some("gfm-plus".into()))
            .unwrap()
            .contains("café"),
        "legacy coverage must remain unchanged"
    );
    assert!(commonmark.contains("\"anchor\":\"shared\""));
    assert!(plus.contains("\"anchor\":\"shared\""));
}

#[test]
fn browser_full_search_keeps_unicode_and_json_escaping() {
    let source = "\u{feff}# Résumé 中\r\n\r\n```text\r\nquote\" slash\\ café 𝄞\r\n```\r\n";
    let full = search_index_full(source, None).unwrap();
    assert!(full.contains("Résumé 中"), "{full}");
    assert!(full.contains("quote\\\" slash\\\\ café 𝄞"), "{full}");
    assert!(!full.contains("\"profile\""));
    let explicit = search_index_full(source, Some("gfm-plus".into())).unwrap();
    assert!(
        explicit.contains("quote\\\" slash\\\\ café 𝄞"),
        "{explicit}"
    );
}

#[test]
fn empty_and_inert_documents_return_an_explicit_empty_full_index() {
    for source in [
        "",
        " \n\t\n",
        "<!-- pagebreak -->\n",
        "<script>hiddenneedle</script>\n",
    ] {
        assert_eq!(
            search_index_full(source, None).unwrap(),
            "{\"schema\":\"fmd-search-index-v1\",\"entries\":[],\"fullContent\":true}",
            "{source:?}"
        );
    }
}
