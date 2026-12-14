//! Actual directional editor transactions over one immutable caller-supplied face.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use franken_markdown::dep_invalidation::{
    BidirectionalFlowSession, FlowAssetReuse, FlowEdit, FlowSessionError,
};
use franken_markdown::display::DisplayItem;
use franken_markdown::flow_display::{
    AssetRequest, AssetResult, FlowDisplayLimits, FlowInlineStyle, FlowLayoutOptions,
    FlowShapingContext, FlowTextRole,
};
use franken_markdown::text::shaping::{ShapeBudget, ShapeOptions};
use franken_markdown::text::{
    Direction, Font, FontId, FontOrigin, OwnedTextRun, TextRunContext, TextRunMetrics,
};
use franken_markdown::{Profile, SourceSpan};

const FACE: &[u8] = include_bytes!("../fmd-font/fonts/test-bidi/FmdBidi.ttf");

fn options() -> FlowLayoutOptions {
    FlowLayoutOptions {
        viewport_width: 90.0,
        body_size: 10.0,
        code_size: 10.0,
        ..Default::default()
    }
}

fn shaper(
    font: &Font,
) -> impl FnMut(
    &str,
    f32,
    FlowTextRole,
    FlowInlineStyle,
    FlowShapingContext,
) -> Result<OwnedTextRun, String>
+ '_ {
    let mut budget = ShapeBudget::new();
    move |text, size, _role, _style, context| {
        let shaped = font
            .shape_budgeted(
                text,
                &ShapeOptions {
                    direction: context.direction,
                    script: context.script,
                    ..Default::default()
                },
                &mut budget,
            )
            .map_err(|error| error.to_string())?;
        let scale = size / f32::from(font.units_per_em);
        let mut run = OwnedTextRun::from_shaped_run(
            TextRunContext {
                font_id: FontId(5),
                font_size: size,
                direction: context.direction,
                script: context.script,
                language: *b"dflt",
                font_origin: FontOrigin::BundledFace,
            },
            &shaped,
            scale,
        )
        .map_err(|error| error.to_string())?;
        run.vertical_metrics = Some(TextRunMetrics {
            ascent: f32::from(font.ascent) * scale,
            descent: -f32::from(font.descent) * scale,
        });
        Ok(run)
    }
}

fn session(source: &str, font: &Font) -> BidirectionalFlowSession {
    BidirectionalFlowSession::new_with_source_options(
        source,
        2,
        FlowDisplayLimits::default(),
        options(),
        Some(Profile::CommonMarkGfm),
        false,
        Direction::RightToLeft,
        shaper(font),
    )
    .unwrap()
}

fn same_as_fresh_layout(session: &BidirectionalFlowSession, font: &Font) {
    let display = if session.code_highlighting() {
        session.engine().to_bidirectional_highlighted_display_list(
            session.layout_options(),
            session.base_direction(),
            shaper(font),
        )
    } else {
        session.engine().to_bidirectional_display_list(
            session.layout_options(),
            session.base_direction(),
            shaper(font),
        )
    }
    .unwrap();
    assert_eq!(session.display(), &display);
    assert_eq!(session.profile(), Some(Profile::CommonMarkGfm));
    assert!(session.display().items().iter().any(|item| matches!(item,
        DisplayItem::Text(text) if text.font_run.as_ref().is_some_and(|r| r.context.direction == Direction::RightToLeft))));
}

fn payload(request: &AssetRequest) -> AssetResult {
    AssetResult {
        request_id: request.id,
        generation: request.generation,
        width: 3,
        height: 2,
        bytes: Some(vec![1, 2, 3]),
    }
}

#[test]
fn source_edits_batches_resizes_and_stale_noops_keep_directional_layout() {
    let font = Font::parse_static(FACE).unwrap();
    let mut s = session("# a\n\n[بَب](#a) 12 34 a", &font);
    same_as_fresh_layout(&s, &font);
    let revision = s.revision();
    let at = s.source().find("12").unwrap();
    let update = s
        .edit(
            revision,
            SourceSpan::new(at, at + 2),
            "56",
            FlowAssetReuse::Invalidate,
            shaper(&font),
        )
        .unwrap();
    assert_eq!(update.revision, revision + 1);
    same_as_fresh_layout(&s, &font);
    let revision = s.revision();
    let a = s.source().find("56").unwrap();
    let b = s.source().find("34").unwrap();
    s.edit_many(
        revision,
        &[
            FlowEdit {
                span: SourceSpan::new(b, b + 2),
                replacement: "78",
            },
            FlowEdit {
                span: SourceSpan::new(a, a + 2),
                replacement: "90",
            },
        ],
        FlowAssetReuse::Invalidate,
        shaper(&font),
    )
    .unwrap();
    assert!(s.source().ends_with("90 78 a"));
    assert_eq!(s.revision(), revision + 1);
    same_as_fresh_layout(&s, &font);
    let before = s.display().clone();
    let source = s.source().to_owned();
    let result = s.replace_source(
        revision,
        "a",
        FlowAssetReuse::Invalidate,
        |_, _, _, _, _| Err("stale calls must not shape".into()),
    );
    assert!(matches!(
        result,
        Err(FlowSessionError::StaleRevision { .. })
    ));
    assert_eq!(s.display(), &before);
    let revision = s.revision();
    let layout_revision = s.layout_revision();
    let update = s
        .replace_source(
            revision,
            &source,
            FlowAssetReuse::Invalidate,
            |_, _, _, _, _| Err("identical source must not shape".into()),
        )
        .unwrap();
    assert!(!update.source_changed);
    assert_eq!(s.layout_revision(), layout_revision);
    s.reflow(
        FlowLayoutOptions {
            viewport_width: 45.0,
            ..options()
        },
        shaper(&font),
    )
    .unwrap();
    assert_eq!(s.revision(), revision);
    assert_eq!(s.layout_revision(), layout_revision + 1);
    same_as_fresh_layout(&s, &font);
}

#[test]
fn layout_source_and_host_failures_preserve_the_entire_published_snapshot() {
    let font = Font::parse_static(FACE).unwrap();
    let mut s = session("a بَب 12 a\n\n![a](a.png)", &font);
    let display = s.display().clone();
    let source = s.source().to_owned();
    let pending = s.pending_assets().to_vec();
    let revision = s.revision();
    let layout_revision = s.layout_revision();
    for bad in [
        FlowLayoutOptions {
            viewport_width: 0.1,
            ..options()
        },
        FlowLayoutOptions {
            max_total_shape_bytes: 1,
            ..options()
        },
    ] {
        assert!(s.reflow(bad, shaper(&font)).is_err());
    }
    assert!(
        s.replace_source(revision, "a א", FlowAssetReuse::Invalidate, shaper(&font))
            .is_err()
    );
    let mut shape = shaper(&font);
    assert!(
        s.reflow(options(), |t, z, r, i, c| {
            let mut run = shape(t, z, r, i, c)?;
            run.context.direction = match c.direction {
                Direction::LeftToRight => Direction::RightToLeft,
                Direction::RightToLeft => Direction::LeftToRight,
            };
            Ok(run)
        })
        .is_err()
    );
    assert_eq!(s.source(), source);
    assert_eq!(s.display(), &display);
    assert_eq!(s.pending_assets(), pending);
    assert_eq!(s.layout_options(), options());
    assert_eq!(
        (s.revision(), s.layout_revision()),
        (revision, layout_revision)
    );
}

#[test]
fn authorized_asset_batches_reuse_and_reload_share_atomic_transactions() {
    let font = Font::parse_static(FACE).unwrap();
    let mut s = session("a بَب 12\n\n![a](one.png)\n\n![b](two.png)", &font);
    let requests = s.pending_assets().to_vec();
    assert_eq!(requests.len(), 2);
    let display = s.display().clone();
    let revision = s.revision();
    let layout_revision = s.layout_revision();
    assert!(
        s.provide_assets(
            vec![payload(&requests[0]), payload(&requests[0])],
            shaper(&font)
        )
        .is_err()
    );
    assert!(
        s.provide_assets(requests.iter().map(payload).collect(), |_, _, _, _, _| Err(
            "host refused this frame".into()
        ))
        .is_err()
    );
    assert_eq!(s.pending_assets(), requests);
    assert_eq!(s.display(), &display);
    assert_eq!(s.layout_revision(), layout_revision);
    s.provide_assets(requests.iter().map(payload).collect(), shaper(&font))
        .unwrap();
    assert!(s.pending_assets().is_empty());
    assert_eq!(s.engine().resolved_assets().len(), 2);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.layout_revision(), layout_revision + 1);
    same_as_fresh_layout(&s, &font);
    let at = s.source().find("12").unwrap();
    let update = s
        .edit(
            revision,
            SourceSpan::new(at, at + 2),
            "34",
            FlowAssetReuse::HostVerifiedUnchanged,
            shaper(&font),
        )
        .unwrap();
    assert_eq!(update.reused_assets.len(), 2);
    assert!(s.pending_assets().is_empty());
    s.reload_assets(s.revision(), shaper(&font)).unwrap();
    assert_eq!(s.pending_assets().len(), 2);
    assert!(s.engine().resolved_assets().is_empty());
    let display = s.display().clone();
    assert!(
        s.provide_asset(payload(&requests[0]), shaper(&font))
            .is_err()
    );
    assert_eq!(s.display(), &display);
    same_as_fresh_layout(&s, &font);
}

#[test]
fn syntax_paint_survives_directional_edits_assets_and_failed_mode_changes() {
    let font = Font::parse_static(FACE).unwrap();
    let mut s = session("a بَب\n\n```javascript\n1+2\n```\n\n![a](a.png)", &font);
    let revision = s.revision();
    s.set_code_highlighting(true, shaper(&font)).unwrap();
    assert!(s.code_highlighting());
    assert_eq!(s.revision(), revision);
    assert!(s.display().items().iter().any(|item| matches!(item,
        DisplayItem::Text(text) if text.color_role == "tok-nu")));
    same_as_fresh_layout(&s, &font);
    let before = s.display().clone();
    assert!(
        s.set_code_highlighting(false, |_, _, _, _, _| Err("host failure".into()))
            .is_err()
    );
    assert!(s.code_highlighting());
    assert_eq!(s.display(), &before);
    let at = s.source().find("1+2").unwrap();
    s.edit(
        revision,
        SourceSpan::new(at, at + 3),
        "3+4",
        FlowAssetReuse::HostVerifiedUnchanged,
        shaper(&font),
    )
    .unwrap();
    let request = s.pending_assets()[0].clone();
    s.provide_asset(payload(&request), shaper(&font)).unwrap();
    s.reflow(
        FlowLayoutOptions {
            viewport_width: 60.0,
            ..options()
        },
        shaper(&font),
    )
    .unwrap();
    assert!(s.code_highlighting());
    same_as_fresh_layout(&s, &font);
    let layout_revision = s.layout_revision();
    s.set_code_highlighting(true, |_, _, _, _, _| Err("same mode must not shape".into()))
        .unwrap();
    assert_eq!(s.layout_revision(), layout_revision);
}
