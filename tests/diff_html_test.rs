//! Complete document content and revision-scoped links in visual comparisons.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::diff::compute_diff;
use franken_markdown::{HtmlOptions, PdfImageAsset, parse_markdown};
use std::io::Write;
use std::process::{Command, Stdio};

fn compare(old: &str, new: &str) -> String {
    compute_diff(
        &parse_markdown(old),
        &parse_markdown(new),
        "before.md",
        "after.md",
    )
    .to_html_with_options(&HtmlOptions::default())
}

fn check_document(html: &str) {
    let mut child = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/diff_html_check.py"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Python is required for independent HTML validation");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(html.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn technical_changes_keep_both_code_tables_and_rendered_formulas() {
    let old = "```rust\nlet old_value = 1;\n```\n\n| Name | Value |\n|---|---|\n| BeforeCell | 1 |\n\n$$\na^2\n$$\n";
    let new = "```rust\nlet new_value = 2;\n```\n\n| Name | Value |\n|---|---|\n| AfterCell | 2 |\n\n$$\nb^3\n$$\n";
    let html = compare(old, new);
    assert!(html.contains("old_value") && html.contains("new_value"));
    assert!(html.contains("BeforeCell") && html.contains("AfterCell"));
    assert_eq!(html.matches("<pre><code").count(), 2);
    assert_eq!(html.matches("<table>").count(), 2);
    assert_eq!(html.matches("<math ").count(), 2);
    assert!(html.contains("tok-"), "shared syntax highlighting missing");
    assert!(html.contains("diff-block-del") && html.contains("diff-block-ins"));
    check_document(&html);
}

#[test]
fn changed_headings_keep_their_real_levels_and_revision_anchors() {
    let html = compare("# Old title\n", "## New title\n");
    assert!(html.contains("<h1 id=\"diff-old-old-title\">"));
    assert!(html.contains("<h2 id=\"diff-new-new-title\">"));
    assert!(html.contains("<del class=\"diff-inline\">Old</del> title"));
    assert!(html.contains("<ins class=\"diff-inline\">New</ins> title"));
    check_document(&html);
}

#[test]
fn footnotes_retain_revision_definitions_repeated_refs_and_nested_citations() {
    let old =
        "First.[^a]\n\nAgain.[^a]\n\n[^a]: Old note with nested.[^b]\n\n[^b]: Old nested body.\n";
    let new =
        "First.[^a]\n\nAgain.[^a]\n\n[^a]: New note with nested.[^b]\n\n[^b]: New nested body.\n";
    let html = compare(old, new);
    for version in ["old", "new"] {
        assert_eq!(
            html.matches(&format!("id=\"diff-{version}-fnref-1\""))
                .count(),
            1
        );
        for id in ["a", "b"] {
            assert!(html.contains(&format!("id=\"diff-{version}-fn-{id}\"")));
            assert!(html.contains(&format!("href=\"#diff-{version}-fn-{id}\"")));
        }
    }
    for content in ["Old note", "New note", "Old nested body", "New nested body"] {
        assert!(html.contains(content), "lost note content: {content}");
    }
    check_document(&html);
}

#[test]
fn duplicate_headings_and_toc_links_stay_with_their_revision() {
    let source =
        "[[_TOC_]]\n\n# Repeat\n\n[First](#repeat) and [second](#repeat-2).\n\n# Repeat\n\nBody.\n";
    let html = compare(source, source);
    for version in ["old", "new"] {
        for id in ["repeat", "repeat-2"] {
            assert_eq!(
                html.matches(&format!("id=\"diff-{version}-{id}\"")).count(),
                1
            );
            assert!(html.contains(&format!("href=\"#diff-{version}-{id}\"")));
        }
    }
    check_document(&html);
}

#[test]
fn inline_images_math_links_and_hard_breaks_use_the_core_renderer() {
    let old =
        "# Section\n\nBefore ![diagram](figure.svg \"Diagram\")  \n*x* and $a$ [jump](#section).\n";
    let new = "# Section\n\nAfter ![diagram](figure.svg \"Diagram\")  \n**x** and $b$ [jump](#section).\n";
    let opts = HtmlOptions {
        image_assets: vec![PdfImageAsset::new(
            "figure.svg",
            include_bytes!("fixtures/pdf/linked-figure.svg").to_vec(),
        )],
        ..HtmlOptions::default()
    };
    let html = compute_diff(&parse_markdown(old), &parse_markdown(new), "old", "new")
        .to_html_with_options(&opts);
    assert_eq!(
        html.matches("<img src=\"data:image/svg+xml;base64,")
            .count(),
        2
    );
    assert_eq!(html.matches("<br>").count(), 2);
    assert_eq!(html.matches("<math ").count(), 2);
    assert!(html.contains("<em><del class=\"diff-inline\">x</del></em>"));
    assert!(html.contains("<strong><ins class=\"diff-inline\">x</ins></strong>"));
    assert!(!html.contains("[Image:"));
    check_document(&html);
}

#[test]
fn changed_unreferenced_definitions_are_visible_without_fake_backlinks() {
    let html = compare(
        "[^unused]: Old unpublished note.\n",
        "[^unused]: New unpublished note.\n",
    );
    assert!(html.contains("Old unpublished note.") && html.contains("New unpublished note."));
    assert_eq!(html.matches("class=\"diff-note-source\"").count(), 2);
    assert!(!html.contains("class=\"footnote-ref\""));
    check_document(&html);
}

#[test]
fn comparison_reuses_safe_urls_css_and_attribute_escaping() {
    let old =
        "Before [unsafe](javascript:alert(1)) <script>alert(2)</script> ![alt](javascript:bad).\n";
    let new =
        "After [unsafe](javascript:alert(3)) <script>alert(4)</script> ![alt](javascript:bad).\n";
    let opts = HtmlOptions {
        lang: Some("en\" onload=\"bad".into()),
        custom_css: Some(".fmd{color:purple}/*</StYle><script>bad</script>*/".into()),
        ..HtmlOptions::default()
    };
    let diff = compute_diff(
        &parse_markdown(old),
        &parse_markdown(new),
        "<script>before</script>",
        "after\"name",
    );
    let html = diff.to_html_with_options(&opts);
    assert!(html.contains("color:purple"));
    assert!(html.contains("&lt;script&gt;"));
    assert!(!html.contains("href=\"javascript:") && !html.contains("src=\"javascript:"));
    assert_eq!(html, diff.to_html_with_options(&opts));
    check_document(&html);
}

#[test]
fn word_highlights_keep_one_authored_link_and_all_nested_styles() {
    let old = "# Target\n\nRead [the **installation** guide](#target \"A \\\"quoted\\\" & safe title\") today.";
    let new =
        "# Target\n\nRead [the **setup** guide](#target \"A \\\"quoted\\\" & safe title\") today.";
    let html = compare(old, new);
    for side in ["old", "new"] {
        assert_eq!(
            html.matches(&format!("href=\"#diff-{side}-target\""))
                .count(),
            1
        );
    }
    assert!(html.contains(
        "<a href=\"#diff-old-target\" title=\"A &quot;quoted&quot; &amp; safe title\">the <strong><del class=\"diff-inline\">installation</del></strong> guide</a>"
    ));
    assert!(html.contains(
        "<a href=\"#diff-new-target\" title=\"A &quot;quoted&quot; &amp; safe title\">the <strong><ins class=\"diff-inline\">setup</ins></strong> guide</a>"
    ));
    assert!(html.contains("+1 words") && html.contains("&minus;1 words"));
    check_document(&html);
}

#[test]
fn adjacent_equal_links_keep_their_separate_original_boundaries() {
    let old = "# Target\n\n[first before](#target)[second stable](#target)";
    let new = "# Target\n\n[first after](#target)[second stable](#target)";
    let html = compare(old, new);
    for side in ["old", "new"] {
        assert_eq!(
            html.matches(&format!("href=\"#diff-{side}-target\""))
                .count(),
            2
        );
        assert!(html.contains(&format!(
            "</a><a href=\"#diff-{side}-target\">second stable</a>"
        )));
    }
    assert!(html.contains("first <del class=\"diff-inline\">before</del></a>"));
    assert!(html.contains("first <ins class=\"diff-inline\">after</ins></a>"));
    check_document(&html);
}

#[test]
fn decorated_link_labels_keep_note_ownership_and_url_admission() {
    let old = "# Target\n\n[Read before[^n] now](#target)\n\n[^n]: Note body.";
    let new = "# Target\n\n[Read after[^n] now](#target)\n\n[^n]: Note body.";
    let html = compare(old, new);
    for side in ["old", "new"] {
        assert_eq!(
            html.matches(&format!("href=\"#diff-{side}-target\""))
                .count(),
            1
        );
        assert!(html.contains(&format!(
            "<sup class=\"footnote-ref\" id=\"diff-{side}-fnref-1\">1</sup> now</a>"
        )));
        assert_eq!(html.matches(&format!("id=\"diff-{side}-fn-n\"")).count(), 1);
    }
    check_document(&html);

    let html = compare(
        "Use [the old guide](javascript:alert(1) \"x\\\" onmouseover=\\\"bad\") now.",
        "Use [the new guide](javascript:alert(1) \"x\\\" onmouseover=\\\"bad\") now.",
    );
    assert!(html.contains("<del class=\"diff-inline\">old</del>"));
    assert!(html.contains("<ins class=\"diff-inline\">new</ins>"));
    assert!(!html.contains("href=\"javascript:"));
    check_document(&html);
}

#[test]
fn unchanged_html_scopes_keep_word_styles_and_changed_tags_use_the_atomic_path() {
    let html = compare(
        "Lead <em>the old words</em> tail.",
        "Lead <em>the new words</em> tail.",
    );
    assert!(html.contains("<em>the <del class=\"diff-inline\">old</del> words</em>"));
    assert!(html.contains("<em>the <ins class=\"diff-inline\">new</ins> words</em>"));
    check_document(&html);

    for (old, new) in [
        (
            "Lead <em>old words</em> tail.",
            "Lead <strong>new words</strong> tail.",
        ),
        (
            "# Target\n\n[<em>old words</em>](#target)",
            "# Target\n\n[<strong>new words</strong>](#target)",
        ),
        (
            "Lead old words tail.",
            "Lead <strong>new words</strong> tail.",
        ),
    ] {
        let html = compare(old, new);
        assert!(html.contains("old words") && html.contains("new words"));
        // The independent HTML parser checks the entire tag stack, so an
        // ins/del boundary cannot cut across an open sanitizer container.
        check_document(&html);
    }
}

#[test]
fn edited_raw_anchor_text_keeps_revision_target_and_note_ownership() {
    let old = "# Target\n\nLead <a href=\"#target\" title=\"Source &amp; title\">the old words[^n]</a> tail.\n\n[^n]: Note body.";
    let new = "# Target\n\nLead <a href=\"#target\" title=\"Source &amp; title\">the new words[^n]</a> tail.\n\n[^n]: Note body.";
    let html = compare(old, new);
    for (side, change, word) in [("old", "del", "old"), ("new", "ins", "new")] {
        assert_eq!(
            html.matches(&format!("href=\"#diff-{side}-target\""))
                .count(),
            1
        );
        assert!(html.contains(&format!(
            "<a href=\"#diff-{side}-target\" title=\"Source &amp; title\">the <{change} class=\"diff-inline\">{word}</{change}> words"
        )));
        assert!(html.contains(&format!(
            "<sup class=\"footnote-ref\" id=\"diff-{side}-fnref-1\">1</sup></a>"
        )));
    }
    assert!(!html.contains("href=\"#target\""));
    check_document(&html);
}
