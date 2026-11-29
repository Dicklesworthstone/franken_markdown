#![cfg(feature = "bundled-faces")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_math::{
    BudgetKind, Budgets, Engine, Layout, MathError, NodeKind, PathSeg, Placed, Span, Style, parse,
    parse_display, to_mathml,
};

fn display(rows: &str) -> String {
    format!(r"\begin{{multline*}}{rows}\end{{multline*}}")
}

fn select(layout: &Layout, range: Span) -> Layout {
    let inside = |span: Span| span.start >= range.start && span.end <= range.end;
    Layout {
        glyphs: layout
            .glyphs
            .iter()
            .filter(|g| inside(g.span))
            .cloned()
            .collect(),
        rules: layout
            .rules
            .iter()
            .filter(|r| inside(r.span))
            .cloned()
            .collect(),
        paths: layout
            .paths
            .iter()
            .filter(|p| inside(p.span))
            .cloned()
            .collect(),
        ..Layout::default()
    }
}

fn ink(engine: &Engine, layout: &Layout) -> [f64; 4] {
    let mut bounds = [
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut add = |x: f64, y: f64| {
        bounds[0] = bounds[0].min(x);
        bounds[1] = bounds[1].max(x);
        bounds[2] = bounds[2].min(y);
        bounds[3] = bounds[3].max(y);
    };
    for contour in fmd_math::paths::resolve_paths(engine, layout).unwrap() {
        add(contour.start.0, contour.start.1);
        for segment in contour.segments {
            match segment {
                PathSeg::Line { to } => add(to.0, to.1),
                PathSeg::Quad { ctrl, to } => {
                    add(ctrl.0, ctrl.1);
                    add(to.0, to.1);
                }
            }
        }
    }
    bounds
}

fn row_ranges(source: &str) -> Vec<Span> {
    let parsed = parse_display(source).unwrap();
    let NodeKind::List(items) = &parsed.body().kind else {
        panic!("display list")
    };
    let NodeKind::Environment { rows, .. } = &items[0].kind else {
        panic!("display rows")
    };
    rows.iter().map(|row| row[0].span).collect()
}

#[test]
fn standalone_multline_preserves_rows_and_emits_semantic_mathml_alignment() {
    let source = display(r"a+b\\c+d\\e+f");
    let parsed = parse_display(&source).unwrap();
    let ranges = row_ranges(&source);
    assert_eq!(ranges.len(), 3);
    assert_eq!(
        ranges
            .iter()
            .map(|s| &source[s.start..s.end])
            .collect::<Vec<_>>(),
        ["a+b", "c+d", "e+f"]
    );
    assert_eq!(parsed.body().span, Span::new(0, source.len()));
    let mathml = to_mathml(parsed.body(), true);
    assert!(mathml.contains("width=\"100%\""), "{mathml}");
    assert!(mathml.contains("displaystyle=\"true\""), "{mathml}");
    assert!(
        mathml.contains("style=\"width:100%;border-spacing:0\""),
        "{mathml}"
    );
    assert_eq!(mathml.matches("<mtr>").count(), 3);
    assert!(mathml.contains("columnalign=\"left\""), "{mathml}");
    assert!(mathml.contains("columnalign=\"center\""), "{mathml}");
    assert!(mathml.contains("columnalign=\"right\""), "{mathml}");
    for alignment in ["left", "center", "right"] {
        assert!(
            mathml.contains(&format!(
                "style=\"text-align:{alignment};padding:0.15em 0\""
            )),
            "{mathml}"
        );
    }
    assert!(
        !mathml.contains("mlabeledtr"),
        "no equation number is invented"
    );
    assert!(fmd_math::mathml_well_formed(&mathml).is_ok());
}

#[test]
fn row_positions_follow_the_actual_host_width_without_scaling_glyphs() {
    let engine = Engine::bundled().unwrap();
    let source = display(r"{\color{red}a+b}\\{\color{blue}c+d}\\{\color{green}e+f}");
    let ranges = row_ranges(&source);
    let narrow = engine.typeset_display(&source, 16.0).unwrap();
    let wide = engine.typeset_display(&source, 40.0).unwrap();
    assert_eq!(narrow.width, 16.0);
    assert_eq!(wide.width, 40.0);
    for (index, range) in ranges.into_iter().enumerate() {
        let a = select(&narrow, range);
        let b = select(&wide, range);
        assert_eq!(a.glyphs.len(), 3);
        assert_eq!(a.glyphs.len(), b.glyphs.len());
        let dx = [0.0, 12.0, 24.0][index];
        for (left, right) in a.glyphs.iter().zip(&b.glyphs) {
            assert!((right.x - left.x - dx).abs() < 1e-9);
            assert_eq!(
                (
                    left.ch, left.span, left.face, left.gid, left.size, left.color
                ),
                (
                    right.ch,
                    right.span,
                    right.face,
                    right.gid,
                    right.size,
                    right.color
                )
            );
            assert_eq!(left.y, right.y);
        }
        let bounds = ink(&engine, &a);
        assert!(
            bounds[0] >= 1.0 - 1e-9 && bounds[1] <= 15.0 + 1e-9,
            "{bounds:?}"
        );
    }
    assert_eq!(wide, engine.typeset_display(&source, 40.0).unwrap());
}

#[test]
fn a_single_row_is_centered_and_keeps_its_intrinsic_glyph_geometry() {
    let engine = Engine::bundled().unwrap();
    let source = display(r"\frac{a+b}{c+d}");
    let a = engine.typeset_display(&source, 12.0).unwrap();
    let b = engine.typeset_display(&source, 24.0).unwrap();
    assert_eq!(a.glyphs.len(), 6);
    assert_eq!(a.glyphs.len(), b.glyphs.len());
    for (left, right) in a.glyphs.iter().zip(&b.glyphs) {
        assert!((right.x - left.x - 6.0).abs() < 1e-9);
        assert_eq!((left.y, left.size), (right.y, right.size));
    }
    let mathml = to_mathml(parse_display(&source).unwrap().body(), true);
    assert!(!mathml.contains("columnalign=\"left\"") && !mathml.contains("columnalign=\"right\""));
}

#[test]
fn tall_rows_and_negative_spacing_keep_complete_ink_inside_nonoverlapping_rows() {
    let engine = Engine::bundled().unwrap();
    let source =
        display(r"\hspace{-3em}\frac{\frac{a}{b}}{c}\\\sqrt{\frac{x^2}{y_2}}\\z\hspace{-5em}");
    let layout = engine.typeset_display(&source, 0.5).unwrap();
    assert!(
        layout.width > 0.5,
        "an impossible column returns the complete fitting measure"
    );
    let mut previous_bottom = None;
    for range in row_ranges(&source) {
        let bounds = ink(&engine, &select(&layout, range));
        assert!(bounds.iter().all(|value| value.is_finite()));
        assert!(bounds[0] >= 1.0 - 1e-9 && bounds[1] <= layout.width - 1.0 + 1e-9);
        if let Some(bottom) = previous_bottom {
            assert!(
                bounds[3] + 0.09 < bottom,
                "overlapping rows: {bounds:?}, {bottom}"
            );
        }
        previous_bottom = Some(bounds[2]);
    }
    assert_eq!(
        layout.order.len(),
        layout.glyphs.len() + layout.rules.len() + layout.paths.len()
    );
    for placed in &layout.order {
        match *placed {
            Placed::Glyph(index) => assert!(index < layout.glyphs.len()),
            Placed::Rule(index) => assert!(index < layout.rules.len()),
            Placed::Path(index) => assert!(index < layout.paths.len()),
        }
    }
}

#[test]
fn an_explicit_outer_tag_keeps_its_existing_whole_display_semantics() {
    let engine = Engine::bundled().unwrap();
    let source = format!(r"{}\tag*{{Energy}}", display(r"a+b\\c+d\\e+f"));
    let tag_start = source.find(r"\tag").unwrap();
    let layout = engine.typeset_display(&source, 40.0).unwrap();
    let body = select(&layout, Span::new(0, tag_start));
    let tag = select(&layout, Span::new(tag_start, source.len()));
    assert_eq!(
        tag.glyphs.iter().map(|g| g.ch).collect::<String>(),
        "Energy"
    );
    let body_ink = ink(&engine, &body);
    let tag_ink = ink(&engine, &tag);
    assert!(body_ink[1] + 0.99 < tag_ink[0]);
    assert!(tag_ink[1] <= layout.width + 1e-9);
    assert!((layout.width - 40.0).abs() < 1e-9);
}

#[test]
fn inline_nested_numbered_and_malformed_uses_are_refused_without_partial_output() {
    let valid = display(r"a\\b");
    let engine = Engine::bundled().unwrap();
    assert_eq!(
        parse(&valid).unwrap_err().unsupported_construct(),
        Some("env:multline*")
    );
    assert!(engine.typeset(&valid, Style::Text).is_err());
    assert!(engine.typeset_text(&valid).is_err());
    for source in [
        format!("{{{valid}}}"),
        format!(r"\sqrt{{{valid}}}"),
        format!("x+{valid}"),
        format!("{valid}+x"),
        format!("{valid}{valid}"),
        format!("{valid}^2"),
        format!(r"{valid}\over 2"),
        display("a&b"),
        display(r"a\tag{inside}\\b"),
        display(r"a\\\shoveleft{b}"),
        r"\begin{multline*}a\\b\end{gather*}".to_owned(),
        r"\begin{multline*}a\\b".to_owned(),
    ] {
        assert!(parse_display(&source).is_err(), "{source}");
        assert!(engine.typeset_display(&source, 20.0).is_err(), "{source}");
    }
    for name in ["equation", "align", "gather", "multline"] {
        let source = format!(r"\begin{{{name}}}a\end{{{name}}}");
        assert_eq!(
            parse_display(&source).unwrap_err().unsupported_construct(),
            Some(format!("env:{name}").as_str())
        );
    }
}

#[test]
fn combined_output_budgets_apply_across_all_rows_and_the_optional_tag() {
    let source = display(r"aa\\bb\\cc");
    let engine = Engine::bundled().unwrap().with_budgets(Budgets {
        max_glyphs: 5,
        ..Budgets::default()
    });
    let error = engine.typeset_display(&source, 20.0).unwrap_err();
    assert!(matches!(
        error,
        MathError::Budget {
            kind: BudgetKind::Glyphs,
            limit: 5,
            ..
        }
    ));
    assert_eq!(&source[error.span().start..error.span().start + 1], "c");
    let source = format!(r"{}\tag*{{xy}}", display(r"aa\\bb"));
    assert!(matches!(
        engine.typeset_display(&source, 20.0),
        Err(MathError::Budget {
            kind: BudgetKind::Glyphs,
            limit: 5,
            ..
        })
    ));

    let engine = Engine::bundled().unwrap();
    let one = engine
        .typeset_display(&display(r"\cancel{x}"), 20.0)
        .unwrap();
    let path_budget = one
        .paths
        .iter()
        .flat_map(|p| &p.contours)
        .map(|c| c.segments.len())
        .sum();
    assert!(path_budget > 0);
    let engine = engine.with_budgets(Budgets {
        max_path_segments: path_budget,
        ..Budgets::default()
    });
    let repeated = display(r"\cancel{x}\\\cancel{y}");
    let error = engine.typeset_display(&repeated, 20.0).unwrap_err();
    assert!(matches!(error, MathError::Budget {
        kind: BudgetKind::PathSegments, limit, ..
    } if limit == path_budget));
    assert_eq!(error.span().start, repeated.find(r"\cancel{y}").unwrap());

    let engine = Engine::bundled().unwrap().with_budgets(Budgets {
        max_input_bytes: 8,
        ..Budgets::default()
    });
    assert!(matches!(
        engine.typeset_display(&source, 20.0),
        Err(MathError::Budget {
            kind: BudgetKind::InputBytes,
            limit: 8,
            ..
        })
    ));
}

#[test]
fn row_macros_and_trailing_breaks_preserve_the_existing_parser_contract() {
    let source = format!(r"\newcommand{{\term}}{{x+y}}{}", display(r"\term\\z\\"));
    let parsed = parse_display(&source).unwrap();
    let mathml = to_mathml(parsed.body(), true);
    assert_eq!(mathml.matches("<mtr>").count(), 2);
    let engine = Engine::bundled().unwrap();
    let layout = engine.typeset_display(&source, 20.0).unwrap();
    assert_eq!(
        layout.glyphs.iter().map(|g| g.ch).collect::<String>(),
        "x+yz"
    );
    assert!(layout.glyphs.iter().all(|g| g.span.end <= source.len()));
    for width in [0.0, -1.0, f64::NAN, f64::INFINITY, 1_000_001.0] {
        assert!(engine.typeset_display(&source, width).is_err());
    }
}
