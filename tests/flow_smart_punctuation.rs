//! Source-aware typography through real Flow parsing, shaping and transactions.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::dep_invalidation::{
    BrowserFlowSession, DependencyGraph, FlowAssetReuse, FlowSession,
};
use franken_markdown::display::DisplayRect;
use franken_markdown::flow_display::{
    AssetResult, DisplayBlock, FlowDisplayError, FlowDisplayLimits, FlowLayoutOptions,
    ResumableFlowDisplay,
};
use franken_markdown::fonts::BundledFlowFonts;
use franken_markdown::{FontFamily, Profile, SourceSpan, parse_markdown_spanned_with_profile};

fn engine(source: &str, batch: usize, smart: bool) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::try_with_limits_and_source_options(
        source,
        batch,
        1,
        FlowDisplayLimits::default(),
        None,
        smart,
    )
    .unwrap();
    engine.process_all().unwrap();
    engine
}

fn browser(source: &str, smart: bool, profile: Option<Profile>) -> BrowserFlowSession {
    BrowserFlowSession::new_with_source_options(
        source,
        "sans",
        FlowLayoutOptions::default(),
        profile,
        smart,
    )
    .unwrap()
}

fn snapshot(state: &BrowserFlowSession) -> String {
    state
        .snapshot_json(state.revision(), state.layout_revision(), 0, 2048, true)
        .unwrap()
}

fn reading(state: &BrowserFlowSession) -> String {
    state
        .reading_json(state.revision(), state.layout_revision(), 0, 2048)
        .unwrap()
}

#[test]
fn source_transform_preserves_original_utf8_spans_and_recoverable_diagnostics() {
    let source = concat!(
        "\u{feff}# \"Café\" -- heading\r\n\r\n",
        "\\\"literal\\\" &quot;entity&quot; -- ...\r\n\r\n",
        "```text\r\n\"code\" -- ...\r\n",
    );
    for profile in [None, Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus)] {
        let original = parse_markdown_spanned_with_profile(source, profile);
        let smart =
            franken_markdown::parse::parse_document_spanned_with_smart_punctuation(source, profile);
        assert_eq!(smart.source_len, source.len());
        assert_eq!(smart.diagnostics, original.diagnostics);
        assert_eq!(smart.provenance_tree(), original.provenance_tree());
        assert_eq!(
            smart.to_document(),
            franken_markdown::parse::parse_with_smart_punctuation(source, profile)
        );
        let fence = smart
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "unclosed_fence")
            .unwrap();
        assert_eq!(fence.span.start, source.find("```text").unwrap());
        assert_eq!(fence.span.end, source.len());
        for (before, after) in original.blocks().iter().zip(smart.blocks()) {
            assert_eq!(after.span, before.span);
            assert!(after.span.slice(source).is_some());
        }
    }
}

#[test]
fn resumed_flow_shapes_prose_and_keeps_literal_code_html_destinations_and_alt_text() {
    let source = concat!(
        "# \"Heading\" -- now\n\n",
        "\"*word*\" ... \\\"literal\\\" &quot;entity&quot; `\"code\" -- ...`\n\n",
        "> \"quote\" --- end\n\n",
        "- \"list\" -- item\n\n",
        "| \"head\" | End |\n| --- | --- |\n| \"cell\" ... | yes |\n\n",
        "[\"quoted\"](https://example.test/a--b?q=...)\n\n",
        "![\"alt\" -- ...](asset--raw.png)\n\n",
        "<div><p>\"html\" -- ...</p></div>\n\n",
        "```text\n\"code\" -- ...\n```\n\n",
        "Use[^n].\n\n[^n]: \"note\" -- end\n",
    );
    let resumed = engine(source, 1, true);
    let whole = engine(source, 64, true);
    assert_eq!(resumed.source(), source);
    assert!(resumed.smart_punctuation());
    assert_eq!(resumed.blocks(), whole.blocks());
    assert_eq!(resumed.unresolved_assets(), whole.unresolved_assets());
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    let display = fonts
        .render(&resumed, FlowLayoutOptions::default())
        .unwrap();
    assert_eq!(
        display,
        fonts.render(&whole, FlowLayoutOptions::default()).unwrap()
    );
    let text = display
        .reading_order()
        .iter()
        .map(|node| node.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "“Heading” – now",
        "“word” … \"literal\" \"entity\" \"code\" -- ...",
        "“quote” — end",
        "“list” – item",
        "“head”",
        "“cell” …",
        "\"html\" -- ...",
        "“note” – end",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text:?}");
    }
    assert!(!text.contains('\0'));
    let asset = &resumed.unresolved_assets()[0];
    assert_eq!(asset.url, "asset--raw.png");
    assert_eq!(asset.alt_text, "\"alt\" -- ...");
    assert!(resumed.blocks().iter().any(|block| matches!(
        block, DisplayBlock::CodeBlock { source, .. } if source == "\"code\" -- ...\n"
    )));
    assert!(
        display
            .anchors()
            .any(|anchor| anchor.anchor_id == "https://example.test/a--b?q=...")
    );
    for (index, _) in resumed.blocks().iter().enumerate() {
        assert!(
            resumed
                .source_span_for_block(index)
                .unwrap()
                .slice(source)
                .is_some()
        );
    }
}

#[test]
fn changed_heading_ids_keep_local_links_bound_to_their_original_heading() {
    let source = concat!(
        "# A--B\n\n# AB\n\n",
        "[First](#a--b) [Second](#ab)\n\n",
        "<a href='#a--b'>HTML</a>\n",
    );
    let engine = engine(source, 1, true);
    let headings: Vec<_> = engine
        .blocks()
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match block {
            DisplayBlock::Heading { .. } => Some(engine.heading_id_for_block(index).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(headings, ["ab", "ab-2"]);
    let links: Vec<_> = (0..engine.blocks().len())
        .flat_map(|index| engine.inline_runs_for_block(index).unwrap_or_default())
        .filter_map(|run| run.active_link_target())
        .collect();
    assert_eq!(links, ["#ab", "#ab-2", "#ab"]);
}

#[test]
fn false_source_options_preserve_existing_browser_bytes_and_true_is_acknowledged() {
    let source = "# \"Café\" -- title\n\n[Go](#café--title)\n";
    let legacy = BrowserFlowSession::new(source, "sans", Default::default()).unwrap();
    let explicit_false = browser(source, false, None);
    assert!(!legacy.smart_punctuation());
    assert_eq!(snapshot(&legacy), snapshot(&explicit_false));
    assert_eq!(reading(&legacy), reading(&explicit_false));
    assert!(!snapshot(&legacy).contains("\"smartPunctuation\""));

    let smart = browser(source, true, None);
    let revision = smart.revision();
    let layout = smart.layout_revision();
    for wire in [
        snapshot(&smart),
        reading(&smart),
        smart.pending_assets_json(revision, 0, 2048).unwrap(),
        smart
            .asset_inventory_json(revision, layout, 0, 2048)
            .unwrap(),
        smart
            .viewport_json(
                revision,
                layout,
                DisplayRect::new(0.0, 0.0, 640.0, 480.0),
                0,
                2048,
                true,
            )
            .unwrap(),
        smart.hit_test_json(revision, layout, 20.0, 20.0).unwrap(),
    ] {
        assert!(wire.contains("\"smartPunctuation\":true"), "{wire}");
    }
    assert_eq!(smart.source(), source);
    assert!(reading(&smart).contains("“Café” – title"));
    assert_eq!(
        smart
            .copy_source(revision, SourceSpan::new(0, source.len()))
            .unwrap(),
        source
    );
}

#[test]
fn browser_edits_and_reflows_preserve_source_policy_and_failed_transactions() {
    let source = "**\"Term\"\n: description** -- end\n";
    let mut state = browser(source, true, Some(Profile::CommonMarkGfm));
    assert!(reading(&state).contains("“Term” : description – end"));
    let start = source.find("Term").unwrap();
    state
        .edit_utf16(1, start, start + 4, "Café", FlowAssetReuse::Invalidate)
        .unwrap();
    assert_eq!(state.source(), source.replace("Term", "Café"));
    assert!(reading(&state).contains("“Café” : description – end"));
    state
        .reflow(
            state.revision(),
            state.layout_revision(),
            FlowLayoutOptions {
                viewport_width: 240.0,
                ..FlowLayoutOptions::default()
            },
        )
        .unwrap();
    state.reload_assets(state.revision()).unwrap();
    assert!(state.smart_punctuation());
    assert_eq!(state.profile(), Some(Profile::CommonMarkGfm));
    assert!(reading(&state).contains("“Café” : description – end"));
    let before = snapshot(&state);
    let original = state.source().to_owned();
    assert!(
        state
            .edit_bytes(
                state.revision(),
                SourceSpan::new(start + 4, start + 5),
                "x",
                FlowAssetReuse::Invalidate
            )
            .is_err()
    );
    assert!(
        state
            .reflow(
                state.revision(),
                state.layout_revision(),
                FlowLayoutOptions {
                    viewport_width: f32::NAN,
                    ..FlowLayoutOptions::default()
                }
            )
            .is_err()
    );
    assert_eq!(state.source(), original);
    assert_eq!(snapshot(&state), before);
}

#[test]
fn source_replacement_and_authorized_asset_reuse_keep_the_same_typography() {
    let fonts = BundledFlowFonts::new(FontFamily::Sans).unwrap();
    let shape = |text: &str, size, role, style| fonts.shape(text, size, role, style);
    let source = "\"Before\" -- text\n\n![\"alt\"](image--raw.png)\n";
    let mut state = FlowSession::new_with_source_options(
        source,
        1,
        FlowDisplayLimits::default(),
        FlowLayoutOptions::default(),
        None,
        true,
        shape,
    )
    .unwrap();
    let request = state.pending_assets()[0].clone();
    state
        .provide_asset(
            AssetResult {
                request_id: request.id,
                generation: request.generation,
                width: 20,
                height: 10,
                bytes: Some(vec![1, 2, 3]),
            },
            shape,
        )
        .unwrap();
    let changed = source.replace("Before", "After");
    let update = state
        .replace_source(
            state.revision(),
            &changed,
            FlowAssetReuse::HostVerifiedUnchanged,
            shape,
        )
        .unwrap();
    assert_eq!(update.reused_assets.len(), 1);
    assert!(state.pending_assets().is_empty());
    assert_eq!(
        state.engine().resolved_assets()[0].bytes,
        Some(vec![1, 2, 3])
    );
    assert!(state.smart_punctuation());
    assert_eq!(
        state.engine().blocks()[0],
        DisplayBlock::Paragraph {
            text: "“After” – text".to_owned()
        }
    );
    let original = state.source().to_owned();
    let display = state.display().clone();
    assert!(
        state
            .replace_source(
                state.revision(),
                &format!("{changed}\nmore"),
                FlowAssetReuse::Invalidate,
                |_, _, _, _| Err("controlled shaping failure".to_owned())
            )
            .is_err()
    );
    assert_eq!(state.source(), original);
    assert_eq!(state.display(), &display);
    assert!(state.smart_punctuation());
    state.reload_assets(state.revision(), shape).unwrap();
    assert_eq!(state.pending_assets().len(), 1);
    assert_eq!(
        state.engine().blocks()[0],
        DisplayBlock::Paragraph {
            text: "“After” – text".to_owned()
        }
    );
}

#[test]
fn browser_asset_batches_preserve_smart_text_receipts_and_all_or_nothing_publication() {
    let source = "\"Ready\" -- now\n\n![one](one.png)\n\n![two](two.png)\n";
    let requests = engine(source, 1, true).unresolved_assets().to_vec();
    assert_eq!(requests.len(), 2);
    let mut state = browser(source, true, None);
    let revision = state.revision();
    let layout = state.layout_revision();
    let before = snapshot(&state);
    let before_reading = reading(&state);
    let before_pending = state.pending_assets_json(revision, 0, 2048).unwrap();
    assert!(before_reading.contains("“Ready” – now"));

    let valid: Vec<_> = requests
        .iter()
        .enumerate()
        .map(|(index, request)| AssetResult {
            request_id: request.id,
            generation: request.generation,
            width: 20 + index as u32 * 10,
            height: 10,
            bytes: Some(vec![index as u8 + 1; index + 2]),
        })
        .collect();
    let mut invalid = valid.clone();
    invalid[1].width = 0;
    assert_eq!(
        state.provide_assets(invalid).unwrap_err().code(),
        "INVALID_ASSET_DIMENSIONS"
    );
    // The first candidate asset was valid, but no prefix may be accepted when
    // a later member fails. No source, rendering, policy or token is published.
    assert_eq!(state.source(), source);
    assert_eq!(state.revision(), revision);
    assert_eq!(state.layout_revision(), layout);
    assert!(state.smart_punctuation());
    assert_eq!(snapshot(&state), before);
    assert_eq!(reading(&state), before_reading);
    assert_eq!(
        state.pending_assets_json(revision, 0, 2048).unwrap(),
        before_pending
    );
    assert!(state.asset_bytes(requests[0].id.0, revision).is_err());

    state.provide_assets(valid.clone()).unwrap();
    assert_eq!(state.source(), source);
    assert_eq!(state.revision(), revision);
    assert_eq!(state.layout_revision(), layout + 1);
    assert!(state.smart_punctuation());
    assert!(reading(&state).contains("“Ready” – now"));
    for (request, result) in requests.iter().zip(&valid) {
        assert_eq!(
            state.asset_bytes(request.id.0, revision).unwrap(),
            result.bytes.as_deref()
        );
    }
    for wire in [
        snapshot(&state),
        reading(&state),
        state.pending_assets_json(revision, 0, 2048).unwrap(),
        state
            .asset_inventory_json(revision, state.layout_revision(), 0, 2048)
            .unwrap(),
    ] {
        assert!(wire.contains("\"smartPunctuation\":true"), "{wire}");
    }
    assert!(
        state
            .pending_assets_json(revision, 0, 2048)
            .unwrap()
            .contains("\"total\":0")
    );
    let accepted = snapshot(&state);
    state.provide_assets(Vec::new()).unwrap();
    assert_eq!(snapshot(&state), accepted);
    assert_eq!(
        state.provide_assets(valid).unwrap_err().code(),
        "UNKNOWN_ASSET_REQUEST"
    );
    assert_eq!(snapshot(&state), accepted);
}

#[test]
fn dependency_reuse_requires_the_same_source_policy_even_for_plain_text() {
    let source = "plain text\n\nunchanged paragraph\n";
    let ordinary = DependencyGraph::scan(source);
    let explicitly_false = DependencyGraph::scan_with_source_options(source, None, false);
    let smart = DependencyGraph::scan_with_source_options(source, None, true);
    assert_eq!(ordinary.compare(&explicitly_false).reusable.len(), 2);
    assert_eq!(smart.compare(&smart).reusable.len(), 2);
    let changed = ordinary.compare(&smart);
    assert!(changed.global_context_changed);
    assert!(changed.reusable.is_empty());
    assert_eq!(changed.dirty_blocks, [0, 1]);
}

#[test]
fn typography_expansion_is_charged_before_any_flow_output_is_published() {
    let limits = FlowDisplayLimits {
        max_output_bytes: 2,
        ..FlowDisplayLimits::default()
    };
    let mut ordinary =
        ResumableFlowDisplay::try_with_limits_and_source_options("--", 1, 1, limits, None, false)
            .unwrap();
    ordinary.process_all().unwrap();
    let mut smart =
        ResumableFlowDisplay::try_with_limits_and_source_options("--", 1, 1, limits, None, true)
            .unwrap();
    assert!(matches!(
        smart.step(),
        Err(FlowDisplayError::BudgetExceeded(_))
    ));
    assert!(smart.blocks().is_empty());
    assert!(smart.unresolved_assets().is_empty());
    assert_eq!(smart.source(), "--");
}
