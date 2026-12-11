//! Exercise the exported book boundary with real parsing and publication.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn chapters() -> (Vec<String>, Vec<String>) {
    (
        vec!["start.md".into(), "target.md".into()],
        vec![
            "# Start--here\n\n[first](target.md#a-b) [second](target.md#ab).\n\nHe said \"it's done\"... a\\-\\-b &quot;plain&quot; and `raw--code`.\n".into(),
            "# A--B\n\n# AB\n\nTerm\n: Definition...\n".into(),
        ],
    )
}

fn configured(profile: Option<&str>, smart: bool) -> FmdBook {
    let (paths, sources) = chapters();
    FmdBook::new_with_source_options(paths, sources, profile.map(str::to_owned), smart).unwrap()
}

fn publications(book: &FmdBook) -> [Vec<u8>; 3] {
    [
        book.render_pdf().unwrap(),
        book.render_epub().unwrap(),
        book.render_site().unwrap(),
    ]
}

#[test]
fn source_options_bind_collision_navigation_and_preserve_literals_at_the_browser_boundary() {
    let book = configured(Some("commonmark-gfm"), true);
    assert!(book.smart_punctuation());
    assert_eq!(book.renderer.book().chapters[0].title, "Start–here");
    let html = book.renderer.render_chapter_html(0).unwrap();
    assert!(html.contains("href=\"target.html#ab\">first"), "{html}");
    assert!(html.contains("href=\"target.html#ab-2\">second"), "{html}");
    assert!(html.contains("“it’s done”… a--b \"plain\""), "{html}");
    assert!(html.contains("<code>raw--code</code>"), "{html}");
    let target = book.renderer.render_chapter_html(1).unwrap();
    assert!(target.contains("id=\"ab\""));
    assert!(target.contains("id=\"ab-2\""));
    assert!(!target.contains("<dl>"));
    assert_eq!(book.renderer.validate_links().unwrap().finding_count(), 0);
    assert!(book.search_index().unwrap().contains("Start–here"));
    let report = book.renderer.verify_pdf().unwrap();
    assert!(
        report
            .destinations
            .iter()
            .filter(|link| link.kind == "link")
            .all(|link| link.status == "resolved")
    );
    assert_eq!(
        book.source_length(),
        chapters().1.iter().map(String::len).sum()
    );
}

#[test]
fn false_source_options_preserve_legacy_constructors_and_all_publication_bytes() {
    for profile in [None, Some("commonmark-gfm"), Some("gfm-plus")] {
        let (paths, sources) = chapters();
        let old = FmdBook::new_with_profile(paths, sources, profile.map(str::to_owned)).unwrap();
        let new = configured(profile, false);
        assert!(!new.smart_punctuation());
        assert_eq!(publications(&new), publications(&old));
        assert_eq!(new.search_index().unwrap(), old.search_index().unwrap());
        assert_eq!(new.source_diagnostics(), old.source_diagnostics());
        assert_eq!(new.validate_links().unwrap(), old.validate_links().unwrap());
    }
}

#[test]
fn retained_typography_switches_rebuild_outputs_without_changing_source_or_assets() {
    let mut book = configured(None, false);
    book.set_metadata(Some("Pinned--metadata".into()), Some("Author".into()), None);
    book.set_custom_css(Some("body{color:#123}".into()));
    book.set_image("figure.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#.to_vec()).unwrap();
    let plain = publications(&book);
    let length = book.source_length();
    let diagnostics = book.source_diagnostics();
    let images = book.renderer.options().pdf_image_assets.clone();
    book.set_smart_punctuation(true).unwrap();
    assert!(book.smart_punctuation());
    assert_eq!(book.source_revision(), 0);
    assert_eq!(book.source_length(), length);
    assert_eq!(book.source_diagnostics(), diagnostics);
    assert_eq!(book.renderer.options().pdf_image_assets, images);
    assert_eq!(
        book.renderer.options().title.as_deref(),
        Some("Pinned--metadata")
    );
    assert_eq!(
        book.renderer.options().custom_css.as_deref(),
        Some("body{color:#123}")
    );
    let smart = publications(&book);
    for (before, after) in plain.iter().zip(&smart) {
        assert_ne!(before, after);
    }
    book.set_smart_punctuation(true).unwrap();
    assert_eq!(publications(&book), smart);
    book.set_authoring_profile(Some("commonmark-gfm".into()))
        .unwrap();
    assert!(book.smart_punctuation());
    assert!(
        !book
            .renderer
            .render_chapter_html(1)
            .unwrap()
            .contains("<dl>")
    );
    book.set_authoring_profile(None).unwrap();
    book.set_smart_punctuation(false).unwrap();
    assert!(!book.smart_punctuation());
    assert_eq!(publications(&book), plain);
    assert_eq!(book.source_revision(), 0);
}

#[test]
fn included_source_edits_and_replacements_retain_typography_and_original_diagnostics() {
    let source = "# Start--here\n\n{{#include parts/shared.md}}\n";
    let included = "\u{feff}Éclair...\r\n\r\n[missing](../missing.md#absent)\r\n\r\n[broken]:\r\n";
    let make = |smart| {
        FmdBook::from_sources_with_options(
            vec!["start.md".into()],
            vec![source.into()],
            vec!["parts/shared.md".into()],
            vec![included.into()],
            None,
            smart,
        )
        .unwrap()
    };
    let mut book = make(true);
    let plain = make(false);
    assert_eq!(book.chapter_count(), 1);
    assert_eq!(book.source_length(), source.len() + included.len());
    assert_eq!(book.source_diagnostics(), plain.source_diagnostics());
    assert_eq!(
        book.validate_links().unwrap(),
        plain.validate_links().unwrap()
    );
    let links = book.renderer.validate_links_with_sources().unwrap();
    let location = links.source_location(0, 0).unwrap();
    let crate::book::BookSourceLocation::Mapped(ranges) = &location.source else {
        panic!("include destination lost its original source location");
    };
    assert_eq!(ranges[0].path, "parts/shared.md");
    assert_eq!(
        &included[ranges[0].start..ranges[0].end],
        "../missing.md#absent"
    );
    assert!(
        book.renderer
            .render_chapter_html(0)
            .unwrap()
            .contains("Éclair…")
    );
    let edited = "\"New\"---text...\n";
    book.update_sources(vec!["parts/shared.md".into()], vec![edited.into()], 0.0)
        .unwrap();
    assert!(book.smart_punctuation());
    assert_eq!(book.source_revision(), 1);
    assert_eq!(book.source_length(), source.len() + edited.len());
    assert!(
        book.renderer
            .render_chapter_html(0)
            .unwrap()
            .contains("“New”—text…")
    );
    book.replace_sources(
        vec!["start.md".into(), "next.md".into()],
        vec![
            source.into(),
            "# Next--chapter\n\n[Start](start.md#start-here)".into(),
        ],
        vec!["parts/shared.md".into()],
        vec![edited.into()],
        1.0,
    )
    .unwrap();
    assert!(book.smart_punctuation());
    assert_eq!(book.source_revision(), 2);
    assert_eq!(book.chapter_count(), 2);
    assert_eq!(book.renderer.book().chapters[1].title, "Next–chapter");
    assert_eq!(book.renderer.validate_links().unwrap().finding_count(), 0);
    assert!(
        book.renderer
            .render_chapter_html(1)
            .unwrap()
            .contains("href=\"start.html#starthere\"")
    );
}

#[test]
fn include_typography_constructor_preserves_legacy_false_and_parse_only_policy() {
    let paths = vec!["one.md".into()];
    let sources = vec!["# One--two\n\n{{#include part.txt}}\n".into()];
    let include_paths = vec!["part.txt".into()];
    let include_sources = vec!["\"Included\"...\n".into()];
    let legacy = FmdBook::from_sources_profiled(
        paths.clone(),
        sources.clone(),
        include_paths.clone(),
        include_sources.clone(),
        Some("commonmark-gfm".into()),
    )
    .unwrap();
    let explicit = FmdBook::from_sources_with_options(
        paths.clone(),
        sources.clone(),
        include_paths,
        include_sources,
        Some("commonmark-gfm".into()),
        false,
    )
    .unwrap();
    assert_eq!(publications(&legacy), publications(&explicit));
    let literal = FmdBook::new_with_source_options(paths, sources, None, true).unwrap();
    let html = literal.renderer.render_chapter_html(0).unwrap();
    assert!(html.contains("{{#include part.txt}}"));
    assert_eq!(literal.renderer.book().chapters[0].title, "One–two");
}
