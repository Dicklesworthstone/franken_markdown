//! Source-aware book typography preserves publication identity and provenance.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::book::{
    BookInput, BookParseOptions, BookRenderer, BookSourceLocation, BookWorkspace,
    LinkSourcePrecision, build_book, build_book_with_diagnostics,
    build_book_with_diagnostics_and_options, build_book_with_options,
};
use franken_markdown::{PdfASettings, PdfOptions, Profile};

fn input(path: &str, source: &str) -> BookInput {
    BookInput {
        path: path.into(),
        source: source.into(),
    }
}

fn smart() -> BookParseOptions {
    BookParseOptions {
        profile: None,
        smart_punctuation: true,
    }
}

fn book() -> Vec<BookInput> {
    vec![
        input(
            "start.md",
            "# Start\n\n[first](target.md#a-b), [second](target.md#ab), [encoded](target.md?view=print#a%2Db), [flat](target.html#ab).\n\n<a href=\"target.md#ab\">HTML target</a>\n\n[external](https://example.invalid/a--b#x)\n",
        ),
        input(
            "target.md",
            "# A--B\n\n# AB\n\n[first](#a-b) [second](#ab) [self](target.md#ab).\n",
        ),
    ]
}

#[test]
fn source_typography_precedes_titles_and_preserves_authored_literals() {
    let source = r#"# "A--B"...

He said "it's done"---twice... a\-\-b &quot;literal&quot; &#39;plain&#39;.

`"--raw"` and $x--y$ and !["alt--"](image--.png "title...").

["label--"](https://example.invalid/a--b?x=... "title...")

<span title="--raw">raw--html</span>
"#;
    let renderer = BookRenderer::new_with_options(&[input("one.md", source)], smart()).unwrap();
    assert_eq!(renderer.book().chapters[0].title, "“A–B”…");
    assert_eq!(renderer.source_length(), source.len());
    assert_eq!(
        renderer.source_diagnostics().chapters()[0].source_bytes,
        source.len()
    );
    let html = renderer.render_chapter_html(0).unwrap();
    assert!(
        html.contains("“it’s done”—twice… a--b \"literal\" 'plain'"),
        "{html}"
    );
    assert!(html.contains("<code>\"--raw\"</code>"));
    assert!(html.contains("https://example.invalid/a--b?x=..."));
    assert!(html.contains("“label–”"));
    assert!(html.contains("alt=\"&quot;alt--&quot;\""));
    assert!(!html.contains('\0'));
    let metadata = BookRenderer::new_with_options(
        &[input(
            "one.md",
            "---\ntitle: Front--title...\n---\n# Body--title\n",
        )],
        smart(),
    )
    .unwrap();
    assert_eq!(metadata.book().chapters[0].title, "Front--title...");
    assert!(
        metadata
            .render_chapter_html(0)
            .unwrap()
            .contains("Body–title")
    );
}

#[test]
fn collisions_queries_safe_html_and_self_links_keep_source_owned_targets() {
    let renderer = BookRenderer::new_with_options(&book(), smart()).unwrap();
    assert_eq!(renderer.validate_links().unwrap().finding_count(), 0);
    let first = renderer.render_chapter_html(0).unwrap();
    for target in [
        "target.html#ab",
        "target.html#ab-2",
        "target.html?view=print#ab",
    ] {
        assert!(
            first.contains(&format!("href=\"{target}\"")),
            "missing {target}: {first}"
        );
    }
    assert!(first.contains("href=\"target.html#ab-2\">HTML target"));
    let target = renderer.render_chapter_html(1).unwrap();
    for id in ["ab", "ab-2"] {
        assert!(target.contains(&format!("id=\"{id}\"")), "{target}");
    }
    assert!(target.contains("href=\"#ab\">first"));
    assert!(target.contains("href=\"#ab-2\">second"));
    assert!(target.contains("href=\"target.html#ab-2\">self"));
    let report = renderer.verify_pdf().unwrap();
    assert!(
        report
            .destinations
            .iter()
            .filter(|reference| reference.kind == "link")
            .all(|reference| reference.status != "unresolved")
    );
    let reference = report
        .destinations
        .iter()
        .find(|reference| {
            reference.parsed_destination.as_deref() == Some("target.md#a-b")
                && reference.chapter == "start.md"
        })
        .unwrap();
    assert_eq!(reference.destination, "/target.md#ab");
    assert_eq!(reference.status, "resolved");
    assert_eq!(reference.source.precision, LinkSourcePrecision::Destination);
    let BookSourceLocation::Mapped(ranges) = &reference.source.source else {
        panic!("missing original location")
    };
    assert_eq!(
        &book()[0].source[ranges[0].start..ranges[0].end],
        "target.md#a-b"
    );
}

#[test]
fn spaced_html_fragments_keep_target_identity_and_valid_encoded_spelling() {
    let local = concat!(
        "# A--B\n\n# AB\n\n# Stable\n\n",
        "<a href=\" &#9;#a%2Db &#9;\">first</a>\n",
        "<a href=\" &#9;#ab &#9;\">second</a>\n",
        "<a href=\" &#9;#st%61ble &#9;\">unchanged</a>\n",
    );
    let cross = concat!(
        "# Start\n\n",
        "<a href=\" &#9;target.md#a%2Db &#9;\">first</a>\n",
        "<a href=\" &#9;target.md#ab &#9;\">second</a>\n",
        "<a href=\" &#9;target.md#st%61ble &#9;\">unchanged</a>\n",
    );
    let renderer = BookRenderer::new_with_options(
        &[input("start.md", cross), input("target.md", local)],
        smart(),
    )
    .unwrap();
    assert_eq!(renderer.validate_links().unwrap().finding_count(), 0);
    for (chapter, prefix) in [(0, "target.html"), (1, "")] {
        let html = renderer.render_chapter_html(chapter).unwrap();
        for (fragment, text) in [
            ("ab", "first"),
            ("ab-2", "second"),
            ("st%61ble", "unchanged"),
        ] {
            assert!(
                html.contains(&format!("href=\"{prefix}#{fragment}\">{text}")),
                "{html}"
            );
        }
    }
    // Source-aware transformation leaves a still-valid literal HTML attribute
    // byte-exact, including its entity and percent-escape spelling.
    let untouched = "href=\" &#9;#st%61ble &#9;\"";
    assert!(
        renderer.book().chapters[1]
            .doc
            .blocks
            .iter()
            .any(|block| match block {
                franken_markdown::Block::HtmlBlock(raw) => raw.contains(untouched),
                franken_markdown::Block::Paragraph(inlines) => inlines.iter().any(|inline| {
                    matches!(inline, franken_markdown::Inline::Html(raw) if raw.contains(untouched))
                }),
                _ => false,
            })
    );
    let standalone = franken_markdown::parse::parse_with_smart_punctuation(local, None);
    let html = franken_markdown::render_html_document(&standalone, &Default::default()).unwrap();
    assert!(html.contains("href=\"#ab-2\">second"), "{html}");
}

#[test]
fn changed_headings_release_reserved_footnote_and_citation_ids() {
    let renderer = BookRenderer::new_with_options(
        &[
            input(
                "start.md",
                "# Start\n\n[body](target.md#fn-x-2) [citation](target.md#fnref-1-2)\n",
            ),
            input(
                "target.md",
                "# fn--x\n\n# fnref--1\n\nReference[^x].\n\n[^x]: A note.\n",
            ),
        ],
        smart(),
    )
    .unwrap();
    let html = renderer.render_chapter_html(0).unwrap();
    assert!(html.contains("href=\"target.html#fn-x\""), "{html}");
    assert!(html.contains("href=\"target.html#fnref-1\""), "{html}");
    assert_eq!(renderer.validate_links().unwrap().finding_count(), 0);
}

#[test]
fn include_diagnostics_and_link_locations_keep_original_utf8_coordinates() {
    let chapters = [input(
        "start.md",
        "# Start--here\n\n{{#include parts/shared.md}}\n",
    )];
    let included = "\u{feff}“Unicode”\r\n\r\nHe said \"yes\"... &quot;literal&quot;.\r\n\r\n[missing](../target.md#missing)\r\n\r\n[broken]:\r\n";
    let resources = [
        input("parts/shared.md", included),
        input("target.md", "# Target"),
    ];
    let plain = BookRenderer::from_sources(&chapters, &resources).unwrap();
    let renderer = BookRenderer::from_sources_with_options(&chapters, &resources, smart()).unwrap();
    assert_eq!(plain.source_diagnostics(), renderer.source_diagnostics());
    assert_eq!(
        renderer.source_length(),
        chapters[0].source.len()
            + resources
                .iter()
                .map(|input| input.source.len())
                .sum::<usize>()
    );
    let plain_links = plain.validate_links_with_sources().unwrap();
    let smart_links = renderer.validate_links_with_sources().unwrap();
    assert_eq!(plain_links, smart_links);
    let location = smart_links.source_location(0, 0).unwrap();
    assert_eq!(location.precision, LinkSourcePrecision::Destination);
    let BookSourceLocation::Mapped(ranges) = &location.source else {
        panic!("missing include location")
    };
    assert_eq!(ranges[0].path, "parts/shared.md");
    assert_eq!(
        &included[ranges[0].start..ranges[0].end],
        "../target.md#missing"
    );
    assert!(
        renderer
            .render_chapter_html(0)
            .unwrap()
            .contains("“yes”… \"literal\"")
    );
}

#[test]
fn workspace_revisions_profile_switches_and_source_sets_keep_typography_policy() {
    let mut chapters = book();
    let mut workspace = BookWorkspace::new_with_options(&chapters, smart()).unwrap();
    workspace.options_mut().title = Some("Edition".into());
    assert!(
        workspace
            .update_sources(&[chapters[1].clone()])
            .unwrap()
            .reparsed_chapters
            .is_empty()
    );
    chapters[1].source = "# AB\n\n# A--B\n\n[first](#a-b) [second](#ab)\n".into();
    let revision = workspace.update_sources(&[chapters[1].clone()]).unwrap();
    assert_eq!(revision.reparsed_chapters, [0, 1]);
    let mut fresh = BookRenderer::new_with_options(&chapters, smart()).unwrap();
    fresh.options_mut().title = Some("Edition".into());
    assert_eq!(
        workspace.render_site().unwrap(),
        fresh.render_site().unwrap()
    );
    assert_eq!(workspace.source_diagnostics(), fresh.source_diagnostics());
    workspace
        .set_authoring_profile(Some(Profile::CommonMarkGfm))
        .unwrap();
    assert!(workspace.parse_options().smart_punctuation);
    assert!(workspace.render_chapter_html(1).unwrap().contains("A–B"));
    let source_revision = workspace.source_revision();
    workspace.set_smart_punctuation(false).unwrap();
    assert_eq!(workspace.source_revision(), source_revision);
    assert!(workspace.render_chapter_html(1).unwrap().contains("A--B"));
    workspace.set_smart_punctuation(true).unwrap();
    chapters.push(input("new.md", "# New--chapter"));
    workspace
        .replace_sources_at_revision(&chapters, &[], source_revision)
        .unwrap();
    assert_eq!(workspace.book().chapters[2].title, "New–chapter");
    assert_eq!(workspace.options().title.as_deref(), Some("Edition"));
}

#[test]
fn retained_renderer_rejects_source_option_changes_until_source_is_reparsed() {
    let mut renderer = BookRenderer::new(&book()).unwrap();
    renderer.options_mut().smart_punctuation = true;
    assert!(renderer.render_site().is_err());
    assert!(renderer.render_site_publication().is_err());
    assert!(renderer.render_chapter_html(0).is_err());
    assert!(renderer.render_chapter_preview(0).is_err());
    assert!(renderer.search_index_json().is_err());
    assert!(renderer.render_epub().is_err());
    assert!(renderer.render_pdf().is_err());
    assert!(renderer.render_pdf_reported().is_err());
    assert!(
        renderer
            .render_pdf_with_options(&PdfOptions::default(), PdfASettings::OFF)
            .is_err()
    );
    assert!(
        renderer
            .render_pdf_with_options_reported(&PdfOptions::default(), PdfASettings::OFF)
            .is_err()
    );
    assert!(renderer.verify_pdf().is_err());
    assert!(renderer.validate_links().is_err());
    assert!(renderer.validate_links_with_sources().is_err());
    let mut workspace = BookWorkspace::new(&book()).unwrap();
    workspace.options_mut().smart_punctuation = true;
    workspace.set_smart_punctuation(true).unwrap();
    assert!(workspace.render_chapter_html(1).unwrap().contains("A–B"));
}

#[test]
fn default_options_preserve_legacy_documents_diagnostics_and_publication_bytes() {
    let inputs = book();
    let old = build_book(&inputs).unwrap();
    let explicit = build_book_with_options(&inputs, BookParseOptions::default()).unwrap();
    assert_eq!(old.chapters[1].doc, explicit.chapters[1].doc);
    assert_eq!(
        build_book_with_diagnostics(&inputs).unwrap().1,
        build_book_with_diagnostics_and_options(&inputs, BookParseOptions::default())
            .unwrap()
            .1
    );
    let old = BookRenderer::new(&inputs).unwrap();
    let explicit = BookRenderer::new_with_options(&inputs, BookParseOptions::default()).unwrap();
    assert_eq!(old.render_site().unwrap(), explicit.render_site().unwrap());
    assert_eq!(old.render_epub().unwrap(), explicit.render_epub().unwrap());
    assert_eq!(old.render_pdf().unwrap(), explicit.render_pdf().unwrap());
}
