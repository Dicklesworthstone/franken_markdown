//! Public rendered-book search uses the publication AST and exact HTML targets.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::book::{BookInput, BookRenderer, BookWorkspace};
use franken_markdown::search_index::build_full_search_index;
use franken_markdown::{PdfImageAsset, Profile, search_index_json};

fn file(path: &str, source: &str) -> BookInput {
    BookInput {
        path: path.to_string(),
        source: source.to_string(),
    }
}

#[test]
fn public_index_contains_expanded_reader_text_and_actual_collision_safe_targets() {
    let chapters = [
        file(
            "guide/start.md",
            "---\nauthor: hidden_frontmatter_author\n---\n# Same\n\n{{#include ../parts/body.md}}\n\n# Same\n\n# fn-cite\n\nRead[^cite].\n\n[^cite]: visible_citation_body\n\n[^unused]: hidden_unused_note\n",
        ),
        file("end.md", "# End\n\nfinal_chapter_text\n"),
    ];
    let resources = [file(
        "parts/body.md",
        "## Shared\n\nincluded_reader_text [visible_link_label](https://example.invalid/hidden_destination).\n\n~~~rust\nsearchable_code();\n~~~\n\n| key | value |\n| --- | --- |\n| timeout | 30 |\n\n<div><p>safe_html_text</p></div>\n\n$E=mc^2$\n",
    )];
    let renderer = BookRenderer::from_sources(&chapters, &resources).unwrap();
    let index = renderer.search_index_json().unwrap();
    assert!(index.contains("\"schema\":\"fmd-book-search-index-v1\""));
    assert!(index.contains("\"source\":\"guide/start.md\",\"page\":\"guide__start.html\""));
    assert!(index.contains("\"source\":\"end.md\",\"page\":\"end.html\""));
    assert!(!index.contains("\"source\":\"parts/body.md\""));
    assert!(index.contains("\"anchor\":\"same-2\""));
    for text in [
        "included_reader_text",
        "visible_link_label",
        "searchable_code();",
        "timeout 30",
        "safe_html_text",
        "E=mc^2",
        "visible_citation_body",
        "final_chapter_text",
    ] {
        assert!(index.contains(text), "missing reader text: {text}");
    }
    for hidden in [
        "hidden_frontmatter_author",
        "hidden_unused_note",
        "hidden_destination",
        "{{#include",
    ] {
        assert!(
            !index.contains(hidden),
            "non-reader source leaked: {hidden}"
        );
    }

    // Compare against emitted HTML, including the footnote whose ordinary ID
    // collides with a real heading. No guessed slug or footnote spelling.
    for (number, chapter) in renderer.book().chapters.iter().enumerate() {
        let html = renderer.render_chapter_html(number).unwrap();
        let full = build_full_search_index(&chapter.doc);
        assert!(index.contains(&search_index_json(&full)));
        for entry in full.entries {
            if !entry.anchor.is_empty() {
                assert!(
                    html.contains(&format!("id=\"{}\"", entry.anchor)),
                    "missing HTML target for {:?}",
                    entry
                );
            }
        }
    }
    assert_eq!(renderer.search_index_json().unwrap(), index);
    assert!(chapters[0].source.contains("{{#include ../parts/body.md}}"));
}

#[test]
fn public_index_is_read_only_and_does_not_admit_or_render_assets() {
    let mut renderer = BookRenderer::new(&[file("book.md", "# Book\n\nVisible text.\n")]).unwrap();
    let doc = renderer.book().chapters[0].doc.clone();
    let bytes = renderer.source_length();
    let index = renderer.search_index_json().unwrap();
    // A deliberately invalid render-only asset makes publication fail. Search
    // remains available because it consumes source ASTs, not image authority.
    renderer.options_mut().pdf_image_assets.push(PdfImageAsset {
        destination: "broken.png".to_string(),
        bytes: Vec::new(),
    });
    assert!(renderer.render_chapter_html(0).is_err());
    assert_eq!(renderer.search_index_json().unwrap(), index);
    assert_eq!(renderer.book().chapters[0].doc, doc);
    assert_eq!(renderer.source_length(), bytes);
}

#[test]
fn retained_index_follows_committed_include_updates_and_preserves_failed_revisions() {
    let chapters = [file("book.md", "# Book\n\n{{#include shared.txt}}\n")];
    let mut workspace =
        BookWorkspace::from_sources(&chapters, &[file("shared.txt", "before_unique")]).unwrap();
    let before = workspace.search_index_json().unwrap();
    assert!(before.contains("before_unique"));
    workspace
        .update_sources(&[file("shared.txt", "after_unique")])
        .unwrap();
    let after = workspace.search_index_json().unwrap();
    assert!(after.contains("after_unique"));
    assert!(!after.contains("before_unique"));
    assert!(
        workspace
            .update_sources(&[file("shared.txt", "{{#include absent.txt}}")])
            .is_err()
    );
    assert_eq!(workspace.search_index_json().unwrap(), after);
}

#[test]
fn retained_index_uses_the_selected_source_dialect_after_profile_changes() {
    let chapters = [file("book.md", "# Book\n\nTerm\n: definition\n")];
    let mut workspace = BookWorkspace::new_with_profile(&chapters, Some(Profile::GfmPlus)).unwrap();
    let extended = workspace.search_index_json().unwrap();
    workspace
        .set_authoring_profile(Some(Profile::CommonMarkGfm))
        .unwrap();
    let commonmark = workspace.search_index_json().unwrap();
    assert_ne!(commonmark, extended);
    assert!(
        commonmark.contains(&search_index_json(&build_full_search_index(
            &workspace.book().chapters[0].doc,
        )))
    );
    workspace
        .set_authoring_profile(Some(Profile::GfmPlus))
        .unwrap();
    assert_eq!(workspace.search_index_json().unwrap(), extended);
}
