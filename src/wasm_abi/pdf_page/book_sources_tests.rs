#![allow(clippy::expect_used)]

use super::{admit_sources, source_bundle};

const SOURCE: &str = "# Start--here\n\n{{#include part.txt}}\n\n[second](target.md#ab)\n";
const TARGET: &str = "# A--B\n\n# AB\n";
const PART: &str = "He said \"yes\"... a\\-\\-b &quot;literal&quot; and `raw--code`.\n";

// Exercise the two complete exported signatures with the same rich source
// capture. The optional final argument is the additive ABI's only difference.
macro_rules! source_pdf {
    ($binding:ident $(, $smart:expr)?) => {
        super::$binding(
            vec!["start.md".into(), "target.md".into()],
            vec![SOURCE.into(), TARGET.into()],
            None, None, None, None, None, false, false,
            vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![],
            None, None, None, false, None, None, false, None, None, false,
            vec![], vec![], false, false, false, vec![], vec![], vec![], None,
            0.0, Some("commonmark-gfm".into()),
            vec!["part.txt".into()], vec![PART.into()], true $(, $smart)?,
        ).expect("source-aware book PDF")
    };
}

#[test]
fn source_typography_one_shot_pdf_uses_the_source_aware_native_book() {
    use crate::book::{BookInput, BookParseOptions, BookRenderer};
    let book = BookRenderer::from_sources_with_options(
        &[
            BookInput {
                path: "start.md".into(),
                source: SOURCE.into(),
            },
            BookInput {
                path: "target.md".into(),
                source: TARGET.into(),
            },
        ],
        &[BookInput {
            path: "part.txt".into(),
            source: PART.into(),
        }],
        BookParseOptions {
            profile: Some(crate::Profile::CommonMarkGfm),
            smart_punctuation: true,
        },
    )
    .expect("native source-aware book");
    let output = source_pdf!(render_book_pdf_configured_source_options, true);
    assert_eq!(
        output.source_length(),
        SOURCE.len() + TARGET.len() + PART.len()
    );
    assert_eq!(output.bytes(), book.render_pdf().expect("native PDF"));
    assert_eq!(book.book().chapters[0].title, "Start–here");
    assert_eq!(
        book.validate_links().expect("bound links").finding_count(),
        0
    );
    let html = book.render_chapter_html(0).expect("chapter HTML");
    assert!(html.contains("“yes”… a--b \"literal\""), "{html}");
    assert!(html.contains("href=\"target.html#ab-2\">second"), "{html}");
    assert_ne!(
        output.bytes(),
        source_pdf!(render_book_pdf_configured_sources).bytes()
    );
}

#[test]
fn false_source_typography_preserves_the_one_shot_pdf_abi_output() {
    let old = source_pdf!(render_book_pdf_configured_sources);
    let new = source_pdf!(render_book_pdf_configured_source_options, false);
    assert_eq!(old.bytes(), new.bytes());
    assert_eq!(old.source_length(), new.source_length());
}

#[test]
fn source_bundle_admission_preserves_roles_and_rejects_mismatched_arrays_and_limits() {
    let (chapters, resources) = source_bundle(
        vec!["one.md".into()],
        vec!["# One".into()],
        vec!["data.txt".into()],
        vec!["line one\r\nline two\r\n".into()],
        true,
    )
    .expect("explicit source roles");
    assert_eq!(chapters.len(), 1);
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].path, "data.txt");
    assert_eq!(resources[0].source, "line one\r\nline two\r\n");

    for (paths, sources, include_paths, include_sources, expand) in [
        (vec![], vec![], vec!["x".into()], vec!["X".into()], true),
        (vec!["a.md".into()], vec![], vec![], vec![], true),
        (
            vec!["a.md".into()],
            vec!["A".into()],
            vec!["x".into()],
            vec![],
            true,
        ),
        (
            vec!["a.md".into()],
            vec!["A".into()],
            vec![],
            vec!["X".into()],
            true,
        ),
        (
            vec!["a.md".into()],
            vec!["A".into()],
            vec!["x".into()],
            vec!["X".into()],
            false,
        ),
        (
            vec!["a.md".into(); 4096],
            vec!["A".into(); 4096],
            vec!["x".into()],
            vec!["X".into()],
            true,
        ),
        (
            vec!["a.md".into(); 4097],
            vec!["A".into(); 4097],
            vec![],
            vec![],
            true,
        ),
    ] {
        assert!(source_bundle(paths, sources, include_paths, include_sources, expand).is_err());
    }

    let roots = vec!["a.md".to_string()];
    let texts = vec!["é".to_string()];
    let parts = vec!["part.txt".to_string()];
    let part_texts = vec!["中".to_string()];
    // 4 + 2 + 8 + 3 UTF-8 bytes: a combined budget, including resource paths,
    // rather than separate allowances for the two independently valid lists.
    assert!(admit_sources(&roots, &texts, &parts, &part_texts, true, 17).is_ok());
    assert!(admit_sources(&roots, &texts, &parts, &part_texts, true, 16).is_err());
    assert!(admit_sources(&roots, &texts, &[], &[], false, 6).is_ok());
}
