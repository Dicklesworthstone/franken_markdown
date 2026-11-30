//! MathML node-walk backend: TeX → MathML goldens, well-formedness, chaos.
//!
//! Every assertion logs `check=<id> subject=<tex> outcome=PASS|FAIL` on stderr.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fmd_math::{
    mathml_well_formed, parse, parse_text, to_mathml, to_mathml_element, to_mathml_with_capacity,
};

fn log_check(id: &str, subject: &str, outcome: &str) {
    eprintln!("check={id} subject={subject} outcome={outcome}");
}

fn assert_ok(id: &str, subject: &str, ok: bool, detail: &str) {
    if ok {
        log_check(id, subject, "PASS");
    } else {
        log_check(id, subject, "FAIL");
        panic!("{id} failed for `{subject}`: {detail}");
    }
}

fn render_display(tex: &str) -> String {
    let node = parse(tex).unwrap_or_else(|e| panic!("parse `{tex}`: {e}"));
    to_mathml(&node, true)
}

fn assert_golden(id: &str, tex: &str, expected: &str) {
    let got = render_display(tex);
    if got != expected {
        log_check(id, tex, "FAIL");
        panic!("{id} golden mismatch for `{tex}`\n expected: {expected}\n      got: {got}");
    }
    if let Err(e) = mathml_well_formed(&got) {
        log_check(id, tex, "FAIL");
        panic!("{id} well-formedness: {e}\n xml: {got}");
    }
    log_check(id, tex, "PASS");
}

fn assert_contains(id: &str, tex: &str, needles: &[&str]) {
    let got = render_display(tex);
    if let Err(e) = mathml_well_formed(&got) {
        log_check(id, tex, "FAIL");
        panic!("{id} well-formedness: {e}\n xml: {got}");
    }
    for n in needles {
        if !got.contains(n) {
            log_check(id, tex, "FAIL");
            panic!("{id} missing `{n}` in `{tex}`\n xml: {got}");
        }
    }
    log_check(id, tex, "PASS");
}

const NS: &str = r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="block">"#;

#[test]
fn identifier_and_number_and_operator() {
    assert_golden("sym-mi", "x", &format!("{NS}<mi>x</mi></math>"));
    assert_golden("sym-mn", "7", &format!("{NS}<mn>7</mn></math>"));
    assert_golden("sym-mo", "+", &format!("{NS}<mo>+</mo></math>"));
}

#[test]
fn fraction_sqrt_scripts() {
    assert_golden(
        "frac",
        r"\frac{a}{b}",
        &format!("{NS}<mfrac><mrow><mi>a</mi></mrow><mrow><mi>b</mi></mrow></mfrac></math>"),
    );
    assert_golden(
        "sqrt",
        r"\sqrt{x}",
        &format!("{NS}<msqrt><mrow><mi>x</mi></mrow></msqrt></math>"),
    );
    assert_contains(
        "mroot",
        r"\sqrt[3]{x}",
        &["<mroot>", "</mroot>", "<mn>3</mn>"],
    );
    assert_contains(
        "msubsup",
        r"x_i^2",
        &["<msubsup>", "<mi>x</mi>", "<mi>i</mi>", "<mn>2</mn>"],
    );
    assert_contains("msup", r"x^2", &["<msup>", "<mi>x</mi>", "<mn>2</mn>"]);
    assert_contains("msub", r"x_i", &["<msub>", "<mi>x</mi>", "<mi>i</mi>"]);
}

#[test]
fn binom_and_left_right_and_accents() {
    assert_contains(
        "binom",
        r"\binom{n}{k}",
        &[
            r#"<mo fence="true" stretchy="true">(</mo>"#,
            r#"<mfrac linethickness="0">"#,
            r#"<mo fence="true" stretchy="true">)</mo>"#,
        ],
    );
    assert_contains(
        "leftright",
        r"\left( \frac{a}{b} \right)",
        &[
            r#"<mo fence="true" stretchy="true">(</mo>"#,
            "<mfrac>",
            r#"<mo fence="true" stretchy="true">)</mo>"#,
        ],
    );
    assert_contains("hat", r"\hat x", &["<mover>", "\u{02C6}", "</mover>"]);
    assert_contains("underline", r"\underline{x}", &["<munder>", "</munder>"]);
}

#[test]
fn environments_become_mtables() {
    assert_contains(
        "matrix",
        r"\begin{matrix} a & b \\ c & d \end{matrix}",
        &[
            "<mtable>",
            "<mtr>",
            "<mtd>",
            "<mi>a</mi>",
            "<mi>d</mi>",
            "</mtable>",
        ],
    );
    assert_contains(
        "pmatrix",
        r"\begin{pmatrix} 0 & 1 \\ 1 & 0 \end{pmatrix}",
        &[
            r#"<mo fence="true" stretchy="true">(</mo>"#,
            "<mtable>",
            r#"<mo fence="true" stretchy="true">)</mo>"#,
        ],
    );
    assert_contains(
        "cases",
        r"\begin{cases} x & x > 0 \\ -x & x \le 0 \end{cases}",
        &[
            r#"<mo fence="true" stretchy="true">{</mo>"#,
            "<mtable",
            "<mtd>",
        ],
    );
    assert_contains(
        "aligned",
        r"\begin{aligned} p &= q \end{aligned}",
        &[r#"columnalign="right left""#, "<mtable"],
    );
}

#[test]
fn opname_limits_phantom_space_font() {
    assert_contains(
        "sin",
        r"\sin x",
        &[r#"<mi mathvariant="normal">sin</mi>"#, "<mi>x</mi>"],
    );
    assert_contains("sum-limits", r"\sum_{n=1}^N", &["<munderover>", "<mo"]);
    assert_contains("phantom", r"\phantom{x}", &["<mphantom>", "<mi>x</mi>"]);
    assert_contains(
        "thinspace",
        r"a\,b",
        &[r#"<mspace width="0.167em">"#, "</mspace>"],
    );
    assert_contains(
        "mathbb",
        r"\mathbb{R}",
        &[r#"<mstyle mathvariant="double-struck">"#],
    );
}

#[test]
fn display_vs_inline_attr() {
    let node = parse("x").unwrap();
    let block = to_mathml(&node, true);
    let inline = to_mathml(&node, false);
    assert_ok(
        "display-block",
        "x",
        block.contains(r#"display="block""#),
        &block,
    );
    assert_ok(
        "display-inline",
        "x",
        inline.contains(r#"display="inline""#),
        &inline,
    );
}

/// amsmath's `\mod` leads with 18 mu in display math and 12 mu inline
/// (fm-eo8l).
#[test]
fn mod_kern_follows_the_display_attr() {
    let node = parse(r"a \mod b").unwrap();
    let block = to_mathml(&node, true);
    let inline = to_mathml(&node, false);
    assert_ok(
        "mod-block",
        r"a \mod b",
        block.contains(r#"<mspace width="1em">"#),
        &block,
    );
    assert_ok(
        "mod-inline",
        r"a \mod b",
        inline.contains(r#"<mspace width="0.667em">"#) && !inline.contains(r#"width="1em""#),
        &inline,
    );
}

/// The layout joins `\longrightarrow`'s CM pieces (fm-fm-long-arrows-joinrel-
/// r11-b2c5); MathML keeps the one Unicode arrow each command means.
#[test]
fn long_arrows_stay_one_mathml_operator() {
    for (tex, mo) in [
        (r"a\longrightarrow b", "<mo>⟶</mo>"),
        (r"a\Longrightarrow b", "<mo>⟹</mo>"),
        (r"a\mapsto b", "<mo>↦</mo>"),
        (r"a\hookrightarrow b", "<mo>↪</mo>"),
    ] {
        assert_contains("long-arrow-mo", tex, &[mo]);
    }
}

#[test]
fn element_path_skips_math_wrapper() {
    let node = parse("x").unwrap();
    let inner = to_mathml_element(&node);
    assert_ok(
        "element-no-math",
        "x",
        !inner.contains("<math") && inner.contains("<mrow>") && inner.contains("<mi>x</mi>"),
        &inner,
    );
}

#[test]
fn well_formedness_rejects_self_close_and_mismatch() {
    let cases = [
        ("self-close", "<math><mspace width=\"1em\"/></math>"),
        ("mismatch", "<math><mi>x</mo></math>"),
        ("bare-amp", "<math><mi>a&b</mi></math>"),
        ("unclosed", "<math><mi>x</mi>"),
    ];
    for (id, xml) in cases {
        let err = mathml_well_formed(xml);
        assert_ok(id, xml, err.is_err(), "expected rejection");
    }
    assert_ok(
        "good-empty-mrow",
        "<mrow></mrow>",
        mathml_well_formed("<mrow></mrow>").is_ok(),
        "empty mrow should pass",
    );
}

#[test]
fn goldens_are_deterministic() {
    let tex = r"\frac{1+\sqrt{x}}{x_i^2}";
    let a = render_display(tex);
    let b = render_display(tex);
    assert_ok("determinism", tex, a == b, "two renders differed");
}

#[test]
fn text_mode_math_island() {
    let node = parse_text("hello $x^2$").unwrap();
    let xml = to_mathml(&node, false);
    if let Err(e) = mathml_well_formed(&xml) {
        log_check("text-island", "hello $x^2$", "FAIL");
        panic!("{e}\n{xml}");
    }
    assert_ok(
        "text-island",
        "hello $x^2$",
        xml.contains("<mtext>") && xml.contains("<msup>"),
        &xml,
    );
}

#[test]
fn xml_escapes_lt_gt_amp() {
    assert_contains("lt", "<", &["&lt;"]);
    assert_contains("gt", ">", &["&gt;"]);
}

#[test]
fn text_ellipsis_keeps_all_three_periods_in_text_and_styled_mathml() {
    for source in [r"\dots", r"\text{\textellipsis}", r"\textbf{\ldots}"] {
        let node = parse_text(source).unwrap();
        let xml = to_mathml(&node, false);
        assert!(mathml_well_formed(&xml).is_ok(), "{source}: {xml}");
        assert!(xml.contains("..."), "{source}: {xml}");
        assert!(!xml.contains('…'), "{source}: {xml}");
    }
}

#[test]
fn styled_text_preserves_inline_math_and_inner_text_faces() {
    for source in [
        r"\textbf{a $\pi$ b}",
        r"\textbf{A \textit{B} C $\pi$}",
        r"\text{a $\frac{1}{2}+x^2$ b}",
        r"\underline{a $\pi$ b}",
    ] {
        let node = parse_text(source).unwrap();
        let xml = to_mathml(&node, false);
        assert!(mathml_well_formed(&xml).is_ok(), "{source}: {xml}");
        if source.contains(r"\pi") {
            assert!(xml.contains("<mi>π</mi>"), "{source}: {xml}");
        }
        if source.contains(r"\textit") {
            assert!(
                xml.contains(r#"<mtext mathvariant="italic">B</mtext>"#),
                "{xml}"
            );
        }
        if source.contains(r"\frac") {
            assert!(xml.contains("<mfrac>") && xml.contains("<msup>"), "{xml}");
        }
        if source.contains(r"\underline") {
            assert!(xml.contains(r#"<munder accentunder="true">"#), "{xml}");
            assert!(xml.contains(r#"<mo stretchy="true">_</mo>"#), "{xml}");
        }
        // MathML structure is a sibling of text tokens, never a child of mtext.
        let mut rest = xml.as_str();
        while let Some(start) = rest.find("<mtext") {
            let inner = &rest[start..];
            let body = &inner[inner.find('>').unwrap() + 1..];
            let end = body.find("</mtext>").unwrap();
            assert!(
                !body[..end].contains('<'),
                "nested structure in mtext: {xml}"
            );
            rest = &body[end + "</mtext>".len()..];
        }
    }
}

#[test]
fn mixed_text_restores_math_mode_and_preserves_scoped_declarations() {
    let source = r"\textbf{a $\mathbf{x}$ \textit{b} \color{red}c}z";
    let node = parse(source).unwrap();
    let xml = to_mathml(&node, false);
    assert!(mathml_well_formed(&xml).is_ok(), "{xml}");
    assert!(xml.contains(r#"<mstyle mathvariant="bold">"#), "{xml}");
    assert!(
        xml.contains(r#"<mtext mathvariant="italic">b</mtext>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"mathcolor="red""#), "{xml}");
    assert!(
        xml.ends_with("<mi>z</mi></math>"),
        "text context leaked: {xml}"
    );
}

#[test]
fn text_underlining_preserves_inherited_faces_and_restores_the_outer_scope() {
    for (command, face) in [
        ("textbf", "bold"),
        ("textit", "italic"),
        ("texttt", "monospace"),
        ("textsf", "sans-serif"),
    ] {
        let source = format!(r"\{command}{{A\underline{{B}}C}}D");
        let xml = to_mathml(&parse_text(&source).unwrap(), false);
        assert!(mathml_well_formed(&xml).is_ok(), "{source}: {xml}");
        assert!(
            xml.contains(r#"<munder accentunder="true">"#)
                && xml.contains(&format!(r#"<mtext mathvariant="{face}">B</mtext>"#))
                && xml.contains(r#"<mo stretchy="true">_</mo>"#),
            "{source}: underlining changed the face: {xml}"
        );
        assert!(
            xml.ends_with("<mtext>D</mtext></math>"),
            "{source}: text face leaked outside its group: {xml}"
        );
    }
    let source = r"\textbf{\underline{A\textrm{B}C}}D";
    let xml = to_mathml(&parse_text(source).unwrap(), false);
    assert!(
        xml.contains(r#"<mtext mathvariant="normal">B</mtext>"#),
        "explicit roman must still override inherited bold: {xml}"
    );
}

#[test]
fn mixed_text_keeps_faces_on_logos_and_nonbreaking_spaces() {
    for (source, face) in [
        (r"\textbf{\TeX~$\pi$}", "bold"),
        (r"\textit{\TeX~$\pi$}", "italic"),
        (r"\texttt{\TeX~$\pi$}", "monospace"),
    ] {
        let xml = to_mathml(&parse_text(source).unwrap(), false);
        assert!(mathml_well_formed(&xml).is_ok(), "{source}: {xml}");
        for text in ["TeX", "\u{00A0}"] {
            assert!(
                xml.contains(&format!(r#"<mtext mathvariant="{face}">{text}</mtext>"#)),
                "{source}: text face lost: {xml}"
            );
        }
        assert!(xml.contains("<mi>π</mi>"), "{source}: {xml}");
    }
}

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn pick<'a, T>(&mut self, pool: &'a [T]) -> &'a T {
        let idx = (self.next() >> 33) as usize % pool.len();
        &pool[idx]
    }
}

const POOL: &[&str] = &[
    "x",
    "y",
    "0",
    "1",
    "+",
    "-",
    "=",
    "(",
    ")",
    "{",
    "}",
    "^",
    "_",
    r"\frac",
    r"\sqrt",
    r"\left",
    r"\right",
    r"\sum",
    r"\hat",
    r"\begin{matrix}",
    r"\end{matrix}",
    "a",
    "b",
    r"\,",
    r"\sin",
    r"\mathbb",
    r"\phantom",
    "&",
    r"\\",
];

#[test]
fn remainder_marker_run_serializes_without_stack_overflow() {
    // Sibling `\color` markers used to recurse one frame each in emit_run.
    let mut tex = String::new();
    for _ in 0..4_096 {
        tex.push_str("\\color{red}");
    }
    tex.push('x');
    let node = parse(&tex).unwrap_or_else(|e| panic!("parse long color run: {e}"));
    let xml = to_mathml(&node, false);
    assert_ok(
        "mathml-color-run-x",
        "4096 markers then x",
        xml.contains('x'),
        &xml,
    );
    if let Err(e) = mathml_well_formed(&xml) {
        log_check("mathml-color-run-wf", "4096 markers", "FAIL");
        panic!(
            "well-formedness: {e}\n xml prefix: {}",
            &xml[..xml.len().min(200)]
        );
    }
    log_check("mathml-color-run-wf", "4096 markers", "PASS");
}

#[test]
fn chaos_parse_then_mathml_never_panics_and_stays_well_formed() {
    let mut rng = Lcg(0x4A7B_0000_F00D);
    let mut parsed = 0u32;
    let mut well = 0u32;
    for i in 0..2_000u32 {
        let len = (rng.next() >> 40) as usize % 24;
        let mut s = String::new();
        for _ in 0..len {
            s.push_str(rng.pick(POOL));
        }
        if let Ok(node) = parse(&s) {
            parsed += 1;
            let xml = to_mathml(&node, true);
            match mathml_well_formed(&xml) {
                Ok(()) => well += 1,
                Err(e) => {
                    log_check("chaos-wf", &s, "FAIL");
                    panic!("iter {i} well-formedness failed: {e}\n tex: {s}\n xml: {xml}");
                }
            }
        }
        if let Ok(node) = parse_text(&s) {
            let xml = to_mathml(&node, false);
            if let Err(e) = mathml_well_formed(&xml) {
                log_check("chaos-text-wf", &s, "FAIL");
                panic!("iter {i} text well-formedness failed: {e}\n tex: {s}\n xml: {xml}");
            }
        }
    }
    log_check(
        "chaos-summary",
        &format!("parsed={parsed} well_formed={well}"),
        "PASS",
    );
    assert_ok(
        "chaos-did-parse",
        "corpus",
        parsed > 0,
        "chaos loop parsed zero inputs",
    );
}

#[test]
fn to_mathml_with_capacity_is_byte_identical_across_hints() {
    // R1 mathml-writer-presize differential: the capacity hint must never
    // leak into the emitted bytes. Sweep hint values (0, tiny, exact,
    // oversized) against the unhinted reference over golden shapes plus
    // styled-group stress (scriptstyle/scriptscriptstyle, the size ladder,
    // color, stacked markers) where the mstyle attr machinery changed from
    // a heap Vec to a stack array and mathsize from a format! String to a
    // stack digit write.
    let cases: &[&str] = &[
        "x",
        "7",
        "+",
        r"\frac{a}{b}",
        r"\sqrt[3]{x}",
        r"x_i^2",
        r"\binom{n}{k}",
        r"\left( \frac{a}{b} \right)",
        r"\begin{matrix} a & b \\ c & d \end{matrix}",
        r"\begin{cases} x & x > 0 \\ -x & x \le 0 \end{cases}",
        r"\begin{aligned} p &= q \end{aligned}",
        r"\sum_{n=1}^N",
        r"a\,b",
        r"\mathbb{R}",
        r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
        r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}",
        r"\nabla \times \mathbf{B} = \mu_0 \mathbf{J} + \mu_0\epsilon_0\frac{\partial \mathbf{E}}{\partial t}",
        r"\scriptstyle x",
        r"\scriptscriptstyle \frac{a}{b}",
        r"\textstyle \sum_{i=1}^n i",
        r"\tiny x",
        r"\footnotesize x + y",
        r"\small \frac{a}{b}",
        r"\large x",
        r"\Large \sum_{n=1}^{\infty} \frac{1}{n^2}",
        r"\huge x",
        r"\color{red} x + y",
        r"\color{#00ff00} \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
        r"\color[HTML]{00FF00} \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
        r"\scriptstyle \color{blue} \tiny x^2 + y^2",
        r"a \color{red} b \color{blue} c",
    ];
    let mut checked = 0u32;
    for tex in cases {
        if let Ok(node) = parse(tex) {
            for display in [true, false] {
                let reference = to_mathml(&node, display);
                for hint in [0usize, 1, 2, 7, 13, tex.len(), tex.len() * 4, 1 << 20] {
                    assert_eq!(
                        to_mathml_with_capacity(&node, display, hint),
                        reference,
                        "hint {hint} diverged for `{tex}` display {display}"
                    );
                }
                checked += 1;
            }
        }
    }
    if let Ok(node) = parse_text("hello $x^2$") {
        let reference = to_mathml(&node, false);
        for hint in [0usize, 1, 31, 1 << 20] {
            assert_eq!(
                to_mathml_with_capacity(&node, false, hint),
                reference,
                "hint {hint} diverged on the parse_text surface"
            );
        }
        checked += 1;
    }
    log_check(
        "capacity-hint-isomorphism",
        &format!("hint sweep vs unhinted over {checked} (tex, display) shapes"),
        "PASS",
    );
    assert!(
        checked > 40,
        "differential corpus shrank unexpectedly: {checked} shapes"
    );
}

#[test]
fn bare_display_rows_keep_alignment_points_cell_scopes_and_authored_empty_cells() {
    let source = r"a&=b&c&={\color{red}d}\\&=e\\x&&y&\\";
    let node = parse(source).unwrap();
    let xml = to_mathml(&node, true);
    mathml_well_formed(&xml).unwrap();
    assert_eq!(xml.matches("<mtr>").count(), 3, "{xml}");
    let rows = xml
        .split("<mtr>")
        .skip(1)
        .map(|s| s.split("</mtr>").next().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter()
            .map(|s| s.matches("<mtd ").count())
            .collect::<Vec<_>>(),
        [4, 2, 4]
    );
    assert!(rows[0].contains("mathcolor="));
    assert!(!rows[1].contains("mathcolor="));
    assert!(rows[1].contains("<mrow></mrow><mo>=</mo>"));
    assert_eq!(xml.matches("text-align:right").count(), 5);
    assert_eq!(xml.matches("text-align:left").count(), 5);
    for ch in ['a', 'b', 'c', 'd', 'e', 'x', 'y'] {
        assert!(xml.contains(&format!("<mi>{ch}</mi>")), "{xml}");
    }
    // A single-column run still has distinct authored rows in EPUB readers.
    let rows_only = to_mathml(&parse(r"a\\b\\").unwrap(), true);
    assert_eq!(rows_only.matches("<mtr>").count(), 2);
    assert!(!rows_only.contains("linebreak="));
    // Tabs inside nested environments never split the outer formula.
    let nested = to_mathml(&parse(r"x+\begin{matrix}a&b\end{matrix}").unwrap(), true);
    assert_eq!(nested.matches("<mtable").count(), 1);
    assert!(!nested.contains("text-align:right"));
}
