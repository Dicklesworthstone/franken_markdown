//! Explicit alignment-pair counts share one bounded parser/grid contract.
#![cfg(feature = "bundled-faces")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_math::{
    BudgetKind, Budgets, ConstructStatus, Engine, Layout, MathError, Node, NodeKind, PathSeg, Span,
    Style, construct_status, mathml_well_formed, parse, parse_display, to_mathml,
};

fn environment(name: &str, count: &str, rows: &str) -> String {
    format!(r"\begin{{{name}}}{count}{rows}\end{{{name}}}")
}

fn parsed_environment(source: &str) -> Node {
    let NodeKind::List(mut items) = parse(source).unwrap().kind else {
        panic!("formula list")
    };
    assert_eq!(items.len(), 1);
    items.pop().unwrap()
}

fn relative_xs(layout: &Layout) -> Vec<f64> {
    let first = layout.glyphs[0].x;
    layout.glyphs.iter().map(|glyph| glyph.x - first).collect()
}

fn ink(engine: &Engine, layout: &Layout, span: Span) -> [f64; 4] {
    let inside = |other: Span| other.start >= span.start && other.end <= span.end;
    let selected = Layout {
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
    };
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
    for contour in fmd_math::paths::resolve_paths(engine, &selected).unwrap() {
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

#[test]
fn registry_and_existing_ast_shape_preserve_exact_unicode_cell_spans() {
    for name in ["alignedat", "alignat*", "split"] {
        assert_eq!(
            construct_status(&format!("env:{name}")),
            ConstructStatus::Supported
        );
    }
    let source = environment("alignedat", "{ 2 }", r"α&=b&c&=d\\x&=y\\");
    let node = parsed_environment(&source);
    assert_eq!(node.span, Span::new(0, source.len()));
    let NodeKind::Environment { name, spec, rows } = node.kind else {
        panic!("existing environment variant")
    };
    assert_eq!(name, "alignedat");
    assert_eq!(spec.as_deref(), Some("2"));
    assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2]);
    let cells: Vec<_> = rows
        .iter()
        .flatten()
        .map(|cell| &source[cell.span.start..cell.span.end])
        .collect();
    assert_eq!(cells, ["α", "=b", "c", "=d", "x", "=y"]);
    assert_eq!(rows[0][0].span.end - rows[0][0].span.start, "α".len());
}

#[test]
fn pair_counts_are_complete_braced_bounded_nonzero_decimal_integers() {
    for name in ["alignedat", "alignat*"] {
        for count in [
            "",
            "0",
            "129",
            "-1",
            "+2",
            "1.5",
            "1 2",
            "{2}",
            "٢",
            "2x",
            r"2\relax",
            "99999999999999999999999999999999999999",
        ] {
            let source = environment(name, &format!("{{{count}}}"), "a&=b");
            let error = parse(&source).unwrap_err();
            assert!(
                matches!(error, MathError::Malformed { .. }),
                "{source}: {error}"
            );
            assert_eq!(error.span().start, format!(r"\begin{{{name}}}").len());
        }
        for count in ["{1}", "{001}", "{ 2\t}", "{128}"] {
            assert!(parse(&environment(name, count, "a&=b")).is_ok());
        }
        for missing in ["", "1", "[t]{1}"] {
            assert!(parse(&environment(name, missing, "a&=b")).is_err());
        }
    }
}

#[test]
fn extra_cells_fail_at_the_original_alignment_tab_and_nested_grids_own_their_tabs() {
    for (name, count, body) in [
        ("alignedat", "{1}", r"α&=b\\c&=d&e"),
        ("alignat*", "{2}", "a&b&c&d&e"),
        ("split", "", "a&b&c"),
    ] {
        let source = environment(name, count, body);
        let error = parse(&source).unwrap_err();
        assert!(matches!(error, MathError::Malformed { .. }));
        assert_eq!(error.span().start, source.rfind('&').unwrap());
    }
    let inner = environment("alignedat", "{2}", r"a&=b&c&=d\\e&=f");
    let outer = environment("split", "", &format!(r"x&={inner}\\y&=z"));
    let NodeKind::Environment { rows, .. } = parsed_environment(&outer).kind else {
        panic!("split")
    };
    assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
    assert!(
        Engine::bundled()
            .unwrap()
            .typeset_display(&outer, 20.0)
            .is_ok()
    );
    for source in [
        r"\begin{alignedat}{1}a&=b\end{split}",
        r"\begin{split}a&=b",
        r"\begin{alignedat}{1}a&=b\tag{row}\end{alignedat}",
    ] {
        assert!(parse_display(source).is_err(), "{source}");
    }
}

#[test]
fn paired_columns_have_no_automatic_gap_and_keep_authored_spacing() {
    let engine = Engine::bundled().unwrap();
    let aligned = engine
        .typeset(&environment("aligned", "", "a&=b&c&=d"), Style::Text)
        .unwrap();
    // Existing calibrated aligned positions, minus its one-em inter-pair gap.
    // These retain relation spacing within each right/left pair.
    let expected = [0.0, 0.80636, 1.86191, 2.29108, 3.0016, 4.05715];
    for name in ["alignedat", "alignat*"] {
        let source = environment(name, "{2}", "a&=b&c&=d");
        let layout = engine.typeset(&source, Style::Text).unwrap();
        assert!((aligned.width - layout.width - 1.0).abs() < 1e-9);
        for (got, expected) in relative_xs(&layout).iter().zip(expected) {
            assert!((got - expected).abs() < 1e-3, "{name}: {got} vs {expected}");
        }
        assert_eq!(
            engine.typeset_display(&source, 12.0).unwrap(),
            engine.typeset_display(&source, 40.0).unwrap()
        );
        // Quad is one em of the bundled text font, whose T1 fontdimen 6 is
        // 0.999755859375, not exactly one normalized math-layout unit.
        let quad = fmd_math::tfm::ECRM1000.param(6);
        let plain = engine
            .typeset(&environment(name, "{2}", "a&=b&cc&=d"), Style::Text)
            .unwrap();
        let spaced = engine
            .typeset(&environment(name, "{2}", r"a&=b&\quad cc&=d"), Style::Text)
            .unwrap();
        assert!(
            (spaced.width - plain.width - quad).abs() < 1e-9,
            "{name}: plain={}, spaced={}, xs={:?} / {:?}",
            plain.width,
            spaced.width,
            relative_xs(&plain),
            relative_xs(&spaced)
        );
        for (index, (plain, spaced)) in plain.glyphs.iter().zip(&spaced.glyphs).enumerate() {
            assert!((spaced.x - plain.x - if index < 3 { 0.0 } else { quad }).abs() < 1e-9);
            assert_eq!(
                (plain.face, plain.gid, plain.size),
                (spaced.face, spaced.gid, spaced.size)
            );
        }
    }
}

#[test]
fn relation_columns_align_across_rows_and_unused_declared_pairs_add_no_space() {
    let engine = Engine::bundled().unwrap();
    let source = environment("alignedat", "{2}", r"a&=b&c&=d\\x+y&=1&u&=v+w");
    let layout = engine.typeset(&source, Style::Display).unwrap();
    let equals: Vec<_> = layout.glyphs.iter().filter(|g| g.ch == '=').collect();
    assert_eq!(equals.len(), 4);
    assert!((equals[0].x - equals[2].x).abs() < 1e-12);
    assert!((equals[1].x - equals[3].x).abs() < 1e-12);
    let one = engine
        .typeset(&environment("alignedat", "{1}", "a&=b"), Style::Text)
        .unwrap();
    let many_source = environment("alignedat", "{128}", "a&=b");
    let many = engine.typeset(&many_source, Style::Text).unwrap();
    assert_eq!(
        (one.width, one.height, one.depth),
        (many.width, many.height, many.depth)
    );
    assert_eq!(relative_xs(&one), relative_xs(&many));
    assert_eq!(
        to_mathml(&parse(&many_source).unwrap(), false)
            .matches("<mtd ")
            .count(),
        2
    );
}

#[test]
fn tall_split_rows_have_nonoverlapping_ink_and_nested_equation_support() {
    let engine = Engine::bundled().unwrap();
    let source = environment(
        "split",
        "",
        r"a&=\frac{\frac{b}{c}}{d}\\e&=\sqrt{\frac{f}{g}}",
    );
    let layout = engine.typeset_display(&source, 20.0).unwrap();
    let NodeKind::Environment { rows, .. } = parsed_environment(&source).kind else {
        panic!("split")
    };
    let spans: Vec<_> = rows
        .iter()
        .map(|row| row.first().unwrap().span.union(row.last().unwrap().span))
        .collect();
    let upper = ink(&engine, &layout, spans[0]);
    let lower = ink(&engine, &layout, spans[1]);
    assert!(
        upper
            .iter()
            .chain(&lower)
            .all(|coordinate| coordinate.is_finite())
    );
    assert!(lower[3] < upper[2], "rows overlap: {upper:?} / {lower:?}");
    for nested in [
        environment("equation*", "", &source),
        format!(r"\left({source}\right)"),
    ] {
        let layout = engine.typeset_display(&nested, 20.0).unwrap();
        assert!(layout.glyphs.len() >= 9);
        assert!(
            layout
                .glyphs
                .iter()
                .all(|g| nested.get(g.span.start..g.span.end).is_some())
        );
    }
}

#[test]
fn macros_keep_call_site_spans_and_cells_force_display_math_style() {
    let engine = Engine::bundled().unwrap();
    let source = r"\newcommand{\lhs}{\alpha+x}\begin{alignedat}{1}\lhs&=b\\c&=d\end{alignedat}";
    let layout = engine.typeset(source, Style::Script).unwrap();
    let call = source.rfind(r"\lhs").unwrap();
    let expected = Span::new(call, call + r"\lhs".len());
    for glyph in layout
        .glyphs
        .iter()
        .filter(|g| matches!(g.ch, 'α' | '+' | 'x'))
    {
        assert_eq!(glyph.span, expected);
        assert_eq!(glyph.size, 1.0);
    }
    let source = environment("alignedat", "{1}", r"a&=\mathchoice{D}{T}{S}{Q}");
    let layout = engine.typeset(&source, Style::ScriptScript).unwrap();
    assert_eq!(
        layout.glyphs.iter().map(|g| g.ch).collect::<String>(),
        "a=D"
    );
}

#[test]
fn mathml_has_zero_gap_aligned_cells_explicit_display_style_and_escaped_text() {
    let source = environment(
        "alignedat",
        "{2}",
        r"a&=\mathchoice{D}{T}{S}{Q}&c&=\text{if $x>0$}\\b&=e",
    );
    let mathml = to_mathml(&parse(&source).unwrap(), false);
    assert!(mathml.contains("<mstyle displaystyle=\"true\" scriptlevel=\"0\">"));
    assert!(mathml.contains("columnalign=\"right left right left\" columnspacing=\"0em\" rowspacing=\"0.3em\" style=\"border-spacing:0\""));
    assert_eq!(mathml.matches("<mtr>").count(), 2);
    assert_eq!(
        mathml.matches("text-align:right;padding:0.15em 0").count(),
        4
    );
    assert_eq!(
        mathml.matches("text-align:left;padding:0.15em 0").count(),
        4
    );
    assert!(mathml.contains("<mrow><mrow></mrow><mo>=</mo>"));
    assert!(mathml.contains("<mi>D</mi>") && !mathml.contains("<mi>T</mi>"));
    assert!(mathml.contains("&gt;") && mathml.contains("<mtext>if "));
    mathml_well_formed(&mathml).unwrap();
    let source = environment("alignat*", "{1}", r"a&=b\pmod{n}");
    let mathml = to_mathml(&parse(&source).unwrap(), false);
    assert!(mathml.contains("<mspace width=\"1em\">"), "{mathml}");
    for name in ["alignedat", "alignat*", "split"] {
        let empty = environment(name, if name == "split" { "" } else { "{1}" }, "");
        mathml_well_formed(&to_mathml(&parse(&empty).unwrap(), false)).unwrap();
    }
}

#[test]
fn previously_supported_environment_mathml_bytes_do_not_change() {
    for (name, spec, attributes) in [
        ("matrix", "", ""),
        ("aligned", "", " columnalign=\"right left\""),
        ("align*", "", " columnalign=\"right left\""),
        ("array", "{lc}", " columnalign=\"left center\""),
    ] {
        let source = environment(name, spec, "a&b");
        let expected = format!(
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"inline\"><mtable{attributes}><mtr><mtd><mrow><mi>a</mi></mrow></mtd><mtd><mrow><mi>b</mi></mrow></mtd></mtr></mtable></math>"
        );
        assert_eq!(
            to_mathml(&parse(&source).unwrap(), false),
            expected,
            "{name}"
        );
    }
}

#[test]
fn alignat_is_a_text_display_boundary_and_numbered_alignat_remains_explicitly_unsupported() {
    let engine = Engine::bundled().unwrap();
    let source = environment("alignat*", "{1}", r"a&=b\\c&=d");
    let text = engine
        .typeset_text(&format!("Before {source} After"))
        .unwrap();
    let y = |ch| text.glyphs.iter().find(|g| g.ch == ch).unwrap().y;
    assert!(y('B') > y('a') && y('c') > y('A'));
    assert!(
        engine
            .typeset(&format!(r"\text{{inside {source}}}"), Style::Text)
            .is_err()
    );
    let numbered = environment("alignat", "{1}", "a&=b");
    assert_eq!(
        construct_status("env:alignat"),
        ConstructStatus::UnsupportedT2
    );
    assert_eq!(
        parse_display(&numbered)
            .unwrap_err()
            .unsupported_construct(),
        Some("env:alignat")
    );
    let tagged = format!(r"{source}\tag*{{Result}}");
    let layout = engine.typeset_display(&tagged, 20.0).unwrap();
    assert_eq!(
        layout
            .glyphs
            .iter()
            .filter(|g| g.span.start >= source.len())
            .map(|g| g.ch)
            .collect::<String>(),
        "Result"
    );
}

#[test]
fn existing_resource_budgets_apply_to_the_complete_grid_and_its_outer_tag() {
    let source = environment("alignedat", "{1}", r"a&=b\\c&=d");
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
    assert_eq!(error.span().start, source.find("=d").unwrap() + 1);
    let engine = Engine::bundled().unwrap().with_budgets(Budgets {
        max_glyphs: 8,
        ..Budgets::default()
    });
    assert!(matches!(
        engine.typeset_display(&format!(r"{source}\tag*{{XYZ}}"), 20.0),
        Err(MathError::Budget {
            kind: BudgetKind::Glyphs,
            limit: 8,
            ..
        })
    ));
    let engine = Engine::bundled().unwrap();
    let one = engine
        .typeset(&environment("split", "", r"x&=\cancel{y}"), Style::Text)
        .unwrap();
    let segments = one
        .paths
        .iter()
        .flat_map(|path| &path.contours)
        .map(|contour| contour.segments.len())
        .sum();
    assert!(segments > 0);
    let engine = engine.with_budgets(Budgets {
        max_path_segments: segments,
        ..Budgets::default()
    });
    let source = environment("split", "", r"x&=\cancel{y}\\z&=\cancel{w}");
    let error = engine.typeset_display(&source, 20.0).unwrap_err();
    assert!(
        matches!(error, MathError::Budget { kind: BudgetKind::PathSegments, limit, .. } if limit == segments)
    );
    assert_eq!(error.span().start, source.find(r"\cancel{w}").unwrap());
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
