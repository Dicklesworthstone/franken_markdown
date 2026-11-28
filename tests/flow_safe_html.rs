//! Actual-source acceptance for shared safe HTML in measured Flow.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use franken_markdown::dep_invalidation::{BrowserFlowSession, FlowSession};
use franken_markdown::display::{AccessibleReadingRole, DisplayItem};
use franken_markdown::flow_display::{
    AssetResult, DisplayBlock, FlowDisplayError, FlowDisplayLimits, FlowLayoutOptions,
    ResumableFlowDisplay,
};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::{FontFamily, Profile, SourceSpan, parse_markdown_spanned};

fn complete(source: &str, batch: usize) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(source, batch);
    engine.process_all().unwrap();
    engine
}

fn heading_ids(engine: &ResumableFlowDisplay) -> Vec<(&str, &str)> {
    engine
        .blocks()
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match block {
            DisplayBlock::Heading { text, .. } => {
                Some((text.as_str(), engine.heading_id_for_block(index).unwrap()))
            }
            _ => None,
        })
        .collect()
}

const TABLE: &str = concat!(
    "<table><tr><th>Region</th><th>Value</th></tr>",
    "<tr><td rowspan='2'>East</td><td><b>1</b></td></tr>",
    "<tr><td><a href='#later'>2</a></td></tr></table>",
);

#[test]
fn html_tables_lists_and_details_become_semantic_flow_with_real_source_envelopes() {
    let source = format!(
        "<div><h2>Intro <em>now</em></h2><ol start='3'><li>First <b>item</b></li><li>Second</li></ol>{TABLE}<details><summary>More</summary><p>Body</p></details></div>\n\n# Later\n"
    );
    let parsed = parse_markdown_spanned(&source);
    assert_eq!(parsed.blocks().len(), 2);
    let span = parsed.blocks()[0].span;
    let engine = complete(&source, 1);
    assert!(
        matches!(&engine.blocks()[0], DisplayBlock::Heading { level: 2, text }
        if text == "Intro now")
    );
    assert!(engine.blocks().iter().any(|block| matches!(
        block, DisplayBlock::ListItem { ordered: true, text } if text == "First item"
    )));
    let rows: Vec<_> = engine
        .blocks()
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match block {
            DisplayBlock::TableHeader { cells } | DisplayBlock::TableRow { cells } => {
                assert_eq!(engine.source_span_for_block(index), Some(span));
                Some(cells.iter().map(String::as_str).collect::<Vec<_>>())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        rows,
        [vec!["Region", "Value"], vec!["East", "1"], vec!["", "2"],]
    );
    for (index, block) in engine.blocks().iter().enumerate() {
        let owned = engine.source_span_for_block(index).unwrap();
        assert!(owned.slice(&source).is_some());
        if !matches!(block, DisplayBlock::Heading { text, .. } if text == "Later") {
            assert_eq!(owned, span);
        }
    }
    let first = engine
        .blocks()
        .iter()
        .position(|block| {
            matches!(
                block, DisplayBlock::ListItem { text, .. } if text == "First item"
            )
        })
        .unwrap();
    assert!(
        engine
            .inline_runs_for_block(first)
            .unwrap()
            .iter()
            .any(|run| run.style.bold)
    );
    let mut resumed = ResumableFlowDisplay::new(&source, 1);
    while let Some(step) = resumed.step().unwrap() {
        assert!(step.blocks.len() <= 1);
    }
    let whole = complete(&source, usize::MAX);
    assert_eq!(resumed.blocks(), whole.blocks());
    assert_eq!(resumed.unresolved_assets(), whole.unresolved_assets());
}

#[test]
fn inline_html_retains_styles_breaks_safe_links_and_inert_unsupported_markup() {
    let source = concat!(
        "Use <b>bold</b> <i>italics</i> <kbd>Ctrl</kbd> <del>old</del><br>",
        "<a href='https://example.test/a?x=1&amp;y=2'>go</a> ",
        "<a href='javascript:alert(1)'>blocked</a> <script>literal</script>",
    );
    let engine = complete(source, 2);
    let DisplayBlock::Paragraph { text } = &engine.blocks()[0] else {
        panic!("inline HTML remains one paragraph");
    };
    assert_eq!(
        text,
        "Use bold italics Ctrl old\ngo blocked <script>literal</script>"
    );
    let runs = engine.inline_runs_for_block(0).unwrap();
    let run = |needle: &str| {
        runs.iter()
            .find(|run| &text[run.range.clone()] == needle)
            .unwrap()
    };
    assert!(run("bold").style.bold);
    assert!(run("italics").style.italic);
    assert!(run("Ctrl").style.code);
    assert!(run("old").style.strikethrough);
    assert_eq!(
        run("go").active_link_target(),
        Some("https://example.test/a?x=1&y=2")
    );
    let blocked = text.find("blocked").unwrap();
    let blocked_run = runs
        .iter()
        .find(|run| run.range.contains(&blocked))
        .unwrap();
    assert_eq!(blocked_run.active_link_target(), None);
    assert_eq!(engine.source(), source);
}

#[test]
fn introduced_headings_do_not_rename_native_ids_or_consume_native_aliases() {
    let source = concat!(
        "<h1>A</h1><h2>A-1</h2><h3>X2</h3>\n\n",
        "# A\n\n# A\n\n# A-2\n\n# X<sup>2</sup>\n",
    );
    let engine = complete(source, 2);
    let headings = heading_ids(&engine);
    assert_eq!(
        &headings[3..],
        [("A", "a"), ("A", "a-2"), ("A-2", "a-2-2"), ("X²", "x2"),]
    );
    assert_eq!(headings[0], ("A", "a-3"));
    assert_ne!(headings[1].1, "a-1");
    assert_ne!(headings[2].1, "x2");
    let second_native = engine
        .blocks()
        .iter()
        .enumerate()
        .filter_map(|(index, block)| matches!(block, DisplayBlock::Heading { .. }).then_some(index))
        .nth(4)
        .unwrap();
    assert_eq!(engine.heading_alias_for_block(second_native), Some("a-1"));
    let unique: BTreeSet<_> = headings.iter().map(|(_, id)| id).collect();
    assert_eq!(unique.len(), headings.len());
}

#[test]
fn rich_html_in_notes_preserves_note_navigation_source_and_heading_aliases() {
    let source = concat!(
        "<h2>Note A</h2>\n\nSee[^n].\n\n",
        "[^n]: ## Note — A\n\n",
        "    <p><b>Note body</b><br>tail</p>\n",
    );
    let parsed = parse_markdown_spanned(source);
    let note_span = parsed.blocks().last().unwrap().span;
    let engine = complete(source, 1);
    let headings = heading_ids(&engine);
    assert!(headings.contains(&("[1]", "fmd:note:1")));
    assert!(headings.contains(&("Note — A", "note-a")));
    assert!(headings.contains(&("Note A", "note-a-2")));
    let note_heading = engine
        .blocks()
        .iter()
        .position(|block| {
            matches!(
                block, DisplayBlock::Heading { text, .. } if text == "Note — A"
            )
        })
        .unwrap();
    assert_eq!(
        engine.heading_alias_for_block(note_heading),
        Some("note--a")
    );
    let body = engine
        .blocks()
        .iter()
        .position(|block| {
            matches!(
                block, DisplayBlock::Paragraph { text } if text == "Note body\ntail"
            )
        })
        .unwrap();
    assert_eq!(engine.source_span_for_block(body), Some(note_span));
    assert!(
        engine
            .inline_runs_for_block(body)
            .unwrap()
            .iter()
            .any(|run| run.style.bold)
    );
    assert!(engine.blocks().iter().enumerate().any(|(index, _)| {
        engine.inline_runs_for_block(index).is_some_and(|runs| {
            runs.iter()
                .any(|run| run.active_link_target() == Some("#fmd:note:1"))
        })
    }));
}

#[test]
fn removed_code_images_keep_one_publication_grant_and_no_invented_reading_content() {
    let source = concat!(
        "<div><pre><img src='pre.svg'></pre>",
        "<code><img src='empty.svg'></code>",
        "<img src='shown.svg' alt='Shown'>",
        "<img src='shown.svg' alt='Shown'></div>",
    );
    let mut engine = complete(source, 1);
    let occurrences: Vec<_> = engine
        .asset_occurrences()
        .map(|(asset, span)| {
            assert_eq!(span.slice(source), Some(source));
            (asset.id, asset.reference.clone())
        })
        .collect();
    assert_eq!(occurrences.len(), 4);
    assert_eq!(
        occurrences
            .iter()
            .filter(|(_, url)| url == "shown.svg")
            .count(),
        2
    );
    assert_eq!(
        occurrences
            .iter()
            .filter(|(_, url)| url == "pre.svg")
            .count(),
        1
    );
    assert_eq!(
        occurrences
            .iter()
            .filter(|(_, url)| url == "empty.svg")
            .count(),
        1
    );
    assert_eq!(engine.unresolved_assets().len(), 4);
    let display = engine.to_display_list();
    assert_eq!(
        display
            .items()
            .iter()
            .filter(|item| matches!(item, DisplayItem::Image(_)))
            .count(),
        2
    );
    assert!(!display.reading_order().iter().any(|node| {
        node.text.contains("pre.svg")
            || node.text.contains("empty.svg")
            || node.text.contains("<img")
    }));
    let old = engine.unresolved_assets().to_vec();
    for request in &old {
        engine
            .provide_asset(AssetResult {
                request_id: request.id,
                generation: request.generation,
                width: 4,
                height: 3,
                bytes: None,
            })
            .unwrap();
    }
    engine.set_generation(2);
    assert_eq!(engine.unresolved_assets().len(), 4);
    assert_eq!(
        engine
            .unresolved_assets()
            .iter()
            .map(|request| request.id)
            .collect::<Vec<_>>(),
        old.iter().map(|request| request.id).collect::<Vec<_>>()
    );
    assert!(
        engine
            .unresolved_assets()
            .iter()
            .all(|request| request.generation == 2)
    );
}

#[test]
fn all_normalized_resource_failures_are_transactional_and_sticky() {
    let cases = [
        (
            "<div><p>A</p><p>B</p></div>",
            FlowDisplayLimits {
                max_ast_nodes: 3,
                ..FlowDisplayLimits::default()
            },
        ),
        (
            "<div><blockquote><blockquote><p>Deep</p></blockquote></blockquote></div>",
            FlowDisplayLimits {
                max_nesting_depth: 1,
                ..FlowDisplayLimits::default()
            },
        ),
        (
            "<div><p>A</p><p>B</p></div>",
            FlowDisplayLimits {
                max_output_blocks: 1,
                ..FlowDisplayLimits::default()
            },
        ),
        (
            "<p>Long content</p>",
            FlowDisplayLimits {
                max_output_bytes: 4,
                ..FlowDisplayLimits::default()
            },
        ),
        (
            "<div><pre><img src='a.svg'><img src='b.svg'></pre></div>",
            FlowDisplayLimits {
                max_asset_requests: 1,
                ..FlowDisplayLimits::default()
            },
        ),
    ];
    for (source, limits) in cases {
        let mut engine = ResumableFlowDisplay::try_with_limits(source, 1, 1, limits).unwrap();
        let first = engine.step().unwrap_err();
        assert!(
            matches!(first, FlowDisplayError::BudgetExceeded(_)),
            "{source}"
        );
        assert!(engine.blocks().is_empty());
        assert!(engine.unresolved_assets().is_empty());
        assert_eq!(engine.step().unwrap_err(), first);
    }
}

#[test]
fn cumulative_padding_refuses_before_expansion_and_native_fallback_stays_available() {
    let sparse = "<table><tr><th colspan='4'>Head</th></tr><tr><td>Body</td></tr></table>";
    let source = format!("<div>{}</div>", sparse.repeat(3));
    let mut engine = ResumableFlowDisplay::try_with_limits(
        &source,
        1,
        1,
        FlowDisplayLimits {
            max_ast_nodes: 16,
            ..FlowDisplayLimits::default()
        },
    )
    .unwrap();
    let error = engine.step().unwrap_err();
    assert!(
        error.to_string().contains("HTML table padding cells"),
        "{error}"
    );
    assert!(engine.blocks().is_empty());
    // The shared per-table export ceiling already chooses visible source rows.
    // A tighter Flow budget must not reject that existing no-grid fallback.
    let source = format!(
        "<table><tr><th colspan='1000'>Head</th></tr>{}</table>",
        "<tr><td>Body</td></tr>".repeat(530),
    );
    let mut fallback = ResumableFlowDisplay::try_with_limits(
        &source,
        32,
        1,
        FlowDisplayLimits {
            max_ast_nodes: 5_000,
            ..FlowDisplayLimits::default()
        },
    )
    .unwrap();
    fallback.process_all().unwrap();
    assert_eq!(fallback.blocks().len(), 531);
    assert!(
        fallback
            .blocks()
            .iter()
            .all(|block| matches!(block, DisplayBlock::Paragraph { .. }))
    );
}

#[test]
fn profile_pagebreaks_comments_and_empty_html_groups_keep_their_existing_meaning() {
    let source = "<!-- quiet -->\n\n<!-- pagebreak -->\n\n<div></div>\n\nAfter";
    for profile in [None, Some(Profile::GfmPlus), Some(Profile::CommonMarkGfm)] {
        let mut engine = ResumableFlowDisplay::try_with_limits_and_profile(
            source,
            1,
            1,
            FlowDisplayLimits::default(),
            profile,
        )
        .unwrap();
        while let Some(step) = engine.step().unwrap() {
            assert!(step.blocks.len() <= 1);
        }
        let rules = engine
            .blocks()
            .iter()
            .filter(|block| matches!(block, DisplayBlock::Rule))
            .count();
        assert_eq!(rules, usize::from(profile != Some(Profile::CommonMarkGfm)));
        assert!(
            matches!(engine.blocks().last(), Some(DisplayBlock::Paragraph { text }) if text == "After")
        );
        assert!(!engine.blocks().iter().any(|block| matches!(
            block, DisplayBlock::Paragraph { text } if text.contains("<!--") || text.contains("<div")
        )));
        assert!(engine.is_finished());
    }
}

#[test]
fn measured_native_and_browser_readers_receive_the_same_html_semantics_and_copy_source() {
    let source = format!("<div><h2>Overview</h2><ol><li>First item</li></ol>{TABLE}</div>");
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    let options = FlowLayoutOptions {
        viewport_width: 420.0,
        ..FlowLayoutOptions::default()
    };
    let session = FlowSession::new(
        &source,
        1,
        FlowDisplayLimits::default(),
        options,
        |text, size, role, style| fonts.shape(text, size, role, style),
    )
    .unwrap();
    let span = SourceSpan::new(0, source.len());
    let mut pending: Vec<_> = session.display().reading_order().iter().collect();
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        pending.extend(node.children.iter());
        nodes.push(node);
    }
    assert!(
        nodes
            .iter()
            .any(|node| { node.role == AccessibleReadingRole::TableCell && node.text == "2" })
    );
    assert!(
        nodes.iter().any(|node| {
            node.role == AccessibleReadingRole::ListItem && node.text == "First item"
        })
    );
    assert!(nodes.iter().all(|node| node.source_span == span));
    assert!(
        session
            .display()
            .items()
            .iter()
            .any(|item| matches!(item, DisplayItem::Text(_)))
    );
    let browser = BrowserFlowSession::new(&source, "sans", options).unwrap();
    let reading = browser
        .reading_json(browser.revision(), browser.layout_revision(), 0, 128)
        .unwrap();
    assert!(reading.contains("Overview"));
    assert!(reading.contains("First item"));
    assert!(!reading.contains("<table"));
    assert_eq!(
        browser.copy_source(browser.revision(), span).unwrap(),
        source
    );
}

#[test]
fn introduced_headings_do_not_exhaust_native_compatibility_aliases() {
    let source = format!("{}\n\n# A — B", "<h2>Generated</h2>".repeat(4_100));
    let engine = complete(&source, usize::MAX);
    let native = engine
        .blocks()
        .iter()
        .position(|block| {
            matches!(
                block, DisplayBlock::Heading { text, .. } if text == "A — B"
            )
        })
        .unwrap();
    assert_eq!(engine.heading_id_for_block(native), Some("a-b"));
    assert_eq!(engine.heading_alias_for_block(native), Some("a--b"));
}
