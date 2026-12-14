//! Geometry and semantic contracts for labeled cancellation and operator side scripts.
#![cfg(feature = "bundled-faces")]
#![allow(clippy::unwrap_used, clippy::panic)]

use fmd_math::{
    BudgetKind, Budgets, ConstructStatus, Engine, Layout, MathError, PathSeg, Style,
    construct_status, parse, parse_display, to_mathml,
};

fn ink(engine: &Engine, layout: &Layout, ch: char) -> [f64; 4] {
    let g = layout.glyphs.iter().find(|g| g.ch == ch).unwrap();
    let font = engine.faces().font(g.face).unwrap();
    assert_ne!(g.gid, 0);
    let [l, b, r, t] = font.glyph_bbox(g.gid).unwrap().map(f64::from);
    let em = g.size / f64::from(font.units_per_em);
    [g.x + em * l, g.y + em * b, g.x + em * r, g.y + em * t]
}

#[test]
fn both_columns_have_real_clearance_and_follow_the_operator_style() {
    let engine = Engine::bundled().unwrap();
    let source = r"\sideset{_a^b}{_c^d}\sum";
    for style in [
        Style::Display,
        Style::Text,
        Style::Script,
        Style::ScriptScript,
    ] {
        let layout = engine.typeset(source, style).unwrap();
        assert_eq!(layout.glyphs.len(), 5);
        assert_eq!(layout.order.len(), 5);
        let op = ink(&engine, &layout, '∑');
        let plain = engine.typeset(r"\sum", style).unwrap();
        let sum = layout.glyphs.iter().find(|g| g.ch == '∑').unwrap();
        assert_eq!(sum.y, plain.glyphs[0].y);
        assert_eq!(sum.size, plain.glyphs[0].size);
        let script = engine.typeset("x_a^b", style).unwrap();
        for (lower, upper, left) in [('a', 'b', true), ('c', 'd', false)] {
            let low = ink(&engine, &layout, lower);
            let high = ink(&engine, &layout, upper);
            assert!(low[3] < high[1]);
            assert!(low[1] >= -layout.depth && high[3] <= layout.height);
            if left {
                assert!(low[2].max(high[2]) < op[0]);
            } else {
                assert!(low[0].min(high[0]) > op[2]);
            }
            for ch in [lower, upper] {
                let g = layout.glyphs.iter().find(|g| g.ch == ch).unwrap();
                assert_eq!(source[g.span.start..g.span.end], ch.to_string());
                let reference = script
                    .glyphs
                    .iter()
                    .find(|g| g.ch == if ch == lower { 'a' } else { 'b' })
                    .unwrap();
                assert_eq!(g.size, reference.size);
            }
        }
    }
    let with_limits = format!("{source}_i^n");
    let limits = engine.typeset(&with_limits, Style::Display).unwrap();
    assert!(ink(&engine, &limits, 'i')[3] < ink(&engine, &limits, 'a')[1]);
    assert!(ink(&engine, &limits, 'n')[1] > ink(&engine, &limits, 'b')[3]);
    let side = engine
        .typeset(&format!(r"{source}\nolimits_i"), Style::Display)
        .unwrap();
    assert!(ink(&engine, &side, 'i')[0] > ink(&engine, &side, 'c')[2]);
    let forced = engine
        .typeset(&format!(r"{source}\limits_i"), Style::Text)
        .unwrap();
    assert!(ink(&engine, &forced, 'i')[3] < ink(&engine, &forced, 'a')[1]);
    let primes = engine
        .typeset(r"\sideset{}{'}{\sum}_n", Style::Display)
        .unwrap();
    assert_eq!(primes.glyphs.iter().filter(|g| g.ch == '′').count(), 1);
}

#[test]
fn cancellation_reserves_its_arrowhead_and_target_and_counts_every_segment() {
    let engine = Engine::bundled().unwrap();
    for style in [
        Style::Display,
        Style::Text,
        Style::Script,
        Style::ScriptScript,
    ] {
        let src = r"\cancelto{0}{x}";
        let actual = engine.typeset(src, style).unwrap();
        assert_eq!(
            (actual.glyphs.len(), actual.paths.len(), actual.order.len()),
            (2, 1, 3)
        );
        let x = ink(&engine, &actual, 'x');
        let zero = ink(&engine, &actual, '0');
        assert_eq!(
            actual.glyphs[0].y,
            engine.typeset("x", style).unwrap().glyphs[0].y
        );
        assert_eq!(
            actual.glyphs[1].size,
            engine.typeset("x^0", style).unwrap().glyphs[1].size
        );
        let path = &actual.paths[0];
        assert_eq!(&src[path.span.start..path.span.end], src);
        let arrow = &path.contours[0];
        assert!(arrow.start.0 < x[0] && arrow.start.1 < x[1]);
        let mut points = vec![arrow.start];
        for seg in &arrow.segments {
            let PathSeg::Line { to } = seg else {
                panic!("straight arrow")
            };
            points.push(*to);
        }
        assert_eq!(points.len(), 7);
        let tip = points[3];
        assert!(tip.0 > x[2] && tip.1 > x[3] && tip.0 < zero[0]);
        assert!(zero[1] > x[3] && zero[3] <= actual.height);
        for (px, py) in points {
            assert!(px >= 0.0 && px <= actual.width && py >= -actual.depth && py <= actual.height);
        }
    }
    let tight = Engine::bundled().unwrap().with_budgets(Budgets {
        max_path_segments: 5,
        ..Budgets::DEFAULT
    });
    assert!(matches!(
        tight.typeset(r"x+\cancelto{0}{x}", Style::Text),
        Err(MathError::Budget {
            kind: BudgetKind::PathSegments,
            at: 2,
            ..
        })
    ));
}

#[test]
fn composed_equation_retains_the_semantic_arguments_and_label_in_narrow_columns() {
    let src = r"\sideset{_a^b}{_c^d}\sum_i^n\cancelto{\frac12}{x}\tag{7}";
    let tree = parse_display(src).unwrap();
    let xml = to_mathml(tree.body(), true);
    fmd_math::mathml_well_formed(&xml).unwrap();
    for text in [
        "<munderover>",
        "<mmultiscripts>",
        "<mprescripts>",
        r#"notation="updiagonalarrow""#,
        "<mfrac>",
    ] {
        assert_eq!(xml.matches(text).count(), 1, "{xml}");
    }
    let engine = Engine::bundled().unwrap();
    for width in [1.0, 10.0, 50.0] {
        let layout = engine.typeset_display(src, width).unwrap();
        assert_eq!(layout.paths.len(), 1);
        assert_eq!(layout.rules.len(), 1);
        let body = ink(&engine, &layout, 'x');
        let target = ink(&engine, &layout, '2');
        let label = ink(&engine, &layout, '(');
        assert!(body[2] < target[0] && target[2] < label[0]);
        assert!(ink(&engine, &layout, ')')[2] <= layout.width + 1e-9);
    }
    let sparse = to_mathml(&parse(r"\sideset{^b}{_c}\prod").unwrap(), false);
    assert!(
        sparse.contains("<none></none><mprescripts></mprescripts><none></none>"),
        "{sparse}"
    );
}

#[test]
fn inventory_requires_real_layout_and_distinguishes_placement_and_undefined_macros() {
    let engine = Engine::bundled().unwrap();
    for (cmd, src) in [
        (r"\tag", r"x\tag{1}"),
        (r"\sideset", r"\sideset{}{'}\sum_n"),
        (r"\cancelto", r"\cancelto{0}{x}"),
    ] {
        assert_eq!(construct_status(cmd), ConstructStatus::Supported);
        assert!(!engine.typeset_display(src, 10.0).unwrap().order.is_empty());
    }
    for src in [r"x\tag{1}", r"y^{\tag{bad}}"] {
        let err = engine.typeset(src, Style::Text).unwrap_err();
        assert!(matches!(err, MathError::Malformed { .. }));
        assert_eq!(err.span().start, src.find(r"\tag").unwrap());
    }
    let dx = engine.typeset(r"\dx", Style::Text).unwrap_err();
    assert_eq!(dx.unsupported_construct(), Some(r"\dx"));
    assert!(dx.to_string().contains(r"\newcommand"));
    assert_eq!(construct_status(r"\dx"), ConstructStatus::UnsupportedT2);
    assert_eq!(construct_status(r"\notacmd"), ConstructStatus::Unknown);
    assert!(
        engine
            .typeset(r"\newcommand{\dx}{\mathrm{d}x}\dx", Style::Text)
            .is_ok()
    );
}

#[test]
fn malformed_and_deep_attachments_fail_at_a_source_boundary() {
    for (src, at) in [
        (r"\sideset{a}{}\sum", 8),
        (r"\sideset{}{}x", 12),
        (r"\sideset{}{}", 12),
        (r"\cancelto{0}x", 12),
        (r"\cancelto{0}{x", 12),
        (r"\cancelto{}{x}", 9),
        (r"\sideset{_a_b}{}\sum", 11),
    ] {
        let err = parse(src).unwrap_err();
        assert!(matches!(err, MathError::Malformed { .. }), "{src}: {err}");
        assert_eq!(err.span().start, at, "{src}: {err}");
    }
    let deep = format!("{}x{}", r"\cancelto{0}{".repeat(65), "}".repeat(65));
    assert!(matches!(
        parse(&deep),
        Err(MathError::Budget {
            kind: BudgetKind::Nesting,
            ..
        })
    ));
}
