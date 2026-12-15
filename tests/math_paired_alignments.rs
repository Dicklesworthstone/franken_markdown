//! Paired equation grids retain their alignment, source and explicit spacing
//! across the publishing renderers and interactive Flow reflow.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::dep_invalidation::{FlowSession, FlowShapeCache, FlowShapeCacheLimits};
use franken_markdown::display::{AccessibleReadingRole, DisplayItem, DisplayPath};
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::{
    FontFamily, HtmlOptions, PageMargins, PageSize, PdfOptions, RenderWarning, parse_markdown,
    render_html, render_html_document, render_html_document_to_writer, render_pdf, render_warnings,
};

const ALIGNEDAT: &str = r"\begin{alignedat}{2}a&=b&\quad c&=d\\u&=v&w&=z\end{alignedat}";
const ALIGNAT: &str = r"\begin{alignat*}{1}x&=y+z\\x+y&=z\end{alignat*}";
const SPLIT: &str = r"\begin{equation*}\begin{split}a&=b+c\\&=d\end{split}\end{equation*}";
const MARKED_PAIRS: &str = r"\begin{alignedat}{2}a&{\color{blue}=}b&c&{\color{red}=}d\\uv&{\color{blue}=}w&xy&{\color{red}=}z\end{alignedat}";

fn markdown(formula: &str) -> String {
    format!("$$\n{formula}\n$$\n")
}

fn flow_options(width: f32) -> FlowLayoutOptions {
    FlowLayoutOptions {
        viewport_width: width,
        ..FlowLayoutOptions::default()
    }
}

fn flow(source: &str, width: f32) -> FlowSession {
    let mut fonts = FlowShapeCache::new(FontFamily::Sans, FlowShapeCacheLimits::default()).unwrap();
    FlowSession::new(
        source,
        32,
        FlowDisplayLimits::default(),
        flow_options(width),
        |text, size, role, style| fonts.shape(text, size, role, style),
    )
    .unwrap()
}

fn paths(session: &FlowSession) -> Vec<&DisplayPath> {
    session
        .display()
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Path(path) => Some(path),
            _ => None,
        })
        .collect()
}

fn assert_pair_table(html: &str, alignment: &str, columns: usize) {
    let opening = format!(
        "<mtable columnalign=\"{alignment}\" columnspacing=\"0em\" \
         rowspacing=\"0.3em\" style=\"border-spacing:0\">"
    );
    assert!(
        html.contains(&format!(
            "<mstyle displaystyle=\"true\" scriptlevel=\"0\">{opening}"
        )),
        "paired grid must force display-style cells: {html}"
    );
    let table = html
        .split_once(&opening)
        .unwrap()
        .1
        .split_once("</mtable>")
        .unwrap()
        .0;
    assert_eq!(table.matches("<mtr>").count(), 2);
    assert_eq!(table.matches("<mtd ").count(), 2 * columns);
    for align in ["right", "left"] {
        assert_eq!(
            table
                .matches(&format!(
                    "<mtd columnalign=\"{align}\" style=\"text-align:{align};padding:0.15em 0\">"
                ))
                .count(),
            columns
        );
    }
}

fn assert_mathml_well_formed(html: &str) {
    for math in html.split("<math ").skip(1) {
        let body = math.split_once("</math>").unwrap().0;
        fmd_math::mathml::mathml_well_formed(&format!("<math {body}</math>")).unwrap();
    }
}

#[test]
fn html_streaming_and_browser_adapter_preserve_semantic_pair_grids() {
    let options = HtmlOptions::default();
    for (formula, alignment, columns) in [
        (ALIGNEDAT, "right left right left", 4),
        (ALIGNAT, "right left", 2),
        (SPLIT, "right left", 2),
    ] {
        let source = markdown(formula);
        let document = parse_markdown(&source);
        let html = render_html_document(&document, &options).unwrap();
        assert_pair_table(&html, alignment, columns);
        assert_mathml_well_formed(&html);
        assert!(!html.contains("<span class=\"math display\">\\["));
        let mut streamed = Vec::new();
        render_html_document_to_writer(&document, &options, &mut streamed).unwrap();
        assert_eq!(streamed, html.as_bytes());
        let browser = franken_markdown::wasm::render_html(&source, &Default::default()).unwrap();
        assert_eq!(browser.bytes, html.as_bytes());
        assert!(browser.diagnostics.is_empty(), "{:?}", browser.diagnostics);
    }
    let inline = render_html(&format!("Before ${ALIGNEDAT}$ after.\n"), &options).unwrap();
    assert!(inline.contains("display=\"inline\""));
    assert_pair_table(&inline, "right left right left", 4);
    assert_mathml_well_formed(&inline);
    let fenced = render_html(&format!("```math\n{ALIGNAT}\n```\n"), &options).unwrap();
    assert_pair_table(&fenced, "right left", 2);
    let tagged = render_html(&markdown(&format!(r"{ALIGNAT}\tag*{{Energy}}")), &options).unwrap();
    assert_pair_table(&tagged, "right left", 2);
    assert_eq!(tagged.matches("class=\"fmd-equation-tag\"").count(), 1);
    assert_mathml_well_formed(&tagged);
}

fn assert_pdf_formula_source(pdf: &[u8], formula: &str) {
    let source = formula
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let structure = String::from_utf8_lossy(pdf);
    assert_eq!(structure.matches("/S /Formula ").count(), 1);
    assert!(structure.contains(&format!("/Alt ({source})")));
    let content = pdf_content::page_content_streams(pdf).join("\n");
    assert!(content.contains(&format!("/ActualText ({source})")));
    assert!(
        content.contains(" c"),
        "formula outlines retain their curves"
    );
}

#[test]
fn pdf_and_svg_draw_every_glyph_and_pdf_preserves_exact_accessible_source() {
    let tagged = format!(r"{ALIGNAT}\tag*{{Energy}}");
    for (formula, glyphs) in [
        (ALIGNEDAT, 12),
        (ALIGNAT, 10),
        (SPLIT, 7),
        (tagged.as_str(), 16),
    ] {
        let source = markdown(formula);
        let document = parse_markdown(&source);
        let options = PdfOptions::default();
        assert!(render_warnings(&document, &options).is_empty());
        let pdf = render_pdf(&source, &options).unwrap();
        assert_pdf_formula_source(&pdf, formula);
        assert_eq!(pdf, render_pdf(&source, &options).unwrap());
        let browser = franken_markdown::wasm::render_pdf(&source, &Default::default()).unwrap();
        assert_eq!(pdf, browser.bytes);
        assert!(browser.diagnostics.is_empty(), "{:?}", browser.diagnostics);
        let (bytes, report, warnings) =
            franken_markdown::svg::render_svg_with_diagnostics(&document, &Default::default());
        assert!(warnings.is_empty(), "{formula}: {warnings:?}");
        assert_eq!(report.glyphs_drawn, glyphs, "{formula}");
        let svg = String::from_utf8(bytes).unwrap();
        assert_eq!(svg.matches("<use href=").count(), glyphs);
        assert!(!svg.contains("foreignObject") && !svg.contains("<text"));
        let state = flow(&source, 400.0);
        assert_eq!(paths(&state).len(), glyphs, "{formula}");
        let reading = state.display().reading_order();
        assert_eq!(reading.len(), 1);
        assert_eq!(reading[0].role, AccessibleReadingRole::Math);
        assert_eq!(reading[0].text, formula);
        assert!(
            paths(&state)
                .iter()
                .all(|path| path.source_span == reading[0].source_span)
        );
    }
}

fn pdf_formula_bounds(formula: &str, width: f32) -> [f32; 4] {
    let source = markdown(formula);
    let mut options = PdfOptions::default();
    options.theme.page.size = PageSize {
        name: "paired-alignments",
        width_pt: width,
        height_pt: 200.0,
    };
    options.theme.page.margins = PageMargins {
        top_pt: 20.0,
        right_pt: 20.0,
        bottom_pt: 20.0,
        left_pt: 20.0,
    };
    let pdf = render_pdf(&source, &options).unwrap();
    assert_pdf_formula_source(&pdf, formula);
    let structure = String::from_utf8_lossy(&pdf);
    let bbox: Vec<f32> = structure
        .split("/BBox [")
        .nth(1)
        .unwrap()
        .split(']')
        .next()
        .unwrap()
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect();
    assert_eq!(bbox.len(), 4);
    assert!(bbox.iter().all(|value| value.is_finite()));
    assert!(bbox[0] >= 19.98 && bbox[2] <= width - 19.98, "{bbox:?}");
    assert!(bbox[1] >= 19.98 && bbox[3] <= 180.02, "{bbox:?}");
    assert!(bbox[0] < bbox[2] && bbox[1] < bbox[3]);
    bbox.try_into().unwrap()
}

#[test]
fn narrow_pdf_columns_fit_complete_paired_formulas_without_clipping() {
    for formula in [ALIGNEDAT, SPLIT] {
        for width in [90.0, 420.0] {
            pdf_formula_bounds(formula, width);
        }
    }
}

#[test]
fn pdf_keeps_alignment_glyphs_at_full_size_when_only_pair_spacing_needs_to_shrink() {
    let formula = r"\begin{align*}a&=b&c&=d\\e&=f&g&=h\end{align*}";
    let [left, bottom, right, top] = pdf_formula_bounds(formula, 150.0);
    let [wide_left, wide_bottom, wide_right, wide_top] = pdf_formula_bounds(formula, 420.0);
    assert!((top - bottom - (wide_top - wide_bottom)).abs() < 0.02);
    // Equal outer margins and two equation pairs leave one third of each
    // additional point of column width between the pairs.
    assert!((wide_right - wide_left - (right - left) - 90.0).abs() < 0.03);
}

fn aligned_relation_x(paths: &[&DisplayPath], color: [f32; 4]) -> f32 {
    let relations: Vec<_> = paths
        .iter()
        .filter(|path| path.fill == Some(color))
        .collect();
    assert_eq!(relations.len(), 2);
    assert!((relations[0].bounds.x - relations[1].bounds.x).abs() < 0.002);
    assert!(relations[0].bounds.bottom() < relations[1].bounds.y);
    relations[0].bounds.x
}

#[test]
fn flow_keeps_relation_columns_and_authored_pair_spacing_through_reflow() {
    let source = markdown(MARKED_PAIRS);
    let mut state = flow(&source, 720.0);
    let original = state.display().clone();
    let mut fonts = FlowShapeCache::new(FontFamily::Sans, FlowShapeCacheLimits::default()).unwrap();
    let blue = [0.0, 0.0, 1.0, 1.0];
    let red = [1.0, 0.0, 0.0, 1.0];
    let first = paths(&state);
    let original_separation = aligned_relation_x(&first, red) - aligned_relation_x(&first, blue);
    let spaced = MARKED_PAIRS
        .replace("&c&", r"&\quad c&")
        .replace("&xy&", r"&\quad xy&");
    let with_quad = flow(&markdown(&spaced), 720.0);
    let spaced_paths = paths(&with_quad);
    let spaced_separation =
        aligned_relation_x(&spaced_paths, red) - aligned_relation_x(&spaced_paths, blue);
    // TeX's quad is the bundled text font's fontdimen6, not exactly 1em:
    // ECRM1000 specifies 0.999755859375 at its design size.
    let quad = fmd_math::tfm::ECRM1000.param(6) * f64::from(flow_options(720.0).body_size);
    assert!(
        (f64::from(spaced_separation - original_separation) - quad).abs() < 0.003,
        "authored quad changes pair separation by {quad}: {original_separation} -> {spaced_separation}"
    );
    for width in [180.0, 48.0, 720.0] {
        state
            .reflow(flow_options(width), |text, size, role, style| {
                fonts.shape(text, size, role, style)
            })
            .unwrap();
        let paths = paths(&state);
        assert_eq!(paths.len(), 14);
        assert!(
            paths
                .iter()
                .all(|path| { path.bounds.x >= -0.002 && path.bounds.right() <= width + 0.002 })
        );
        assert!(aligned_relation_x(&paths, red) > aligned_relation_x(&paths, blue));
        let reading = state.display().reading_order();
        assert_eq!(reading.len(), 1);
        assert_eq!(reading[0].text, MARKED_PAIRS);
        assert_eq!(reading[0].role, AccessibleReadingRole::Math);
        assert!(
            paths
                .iter()
                .all(|path| path.source_span == reading[0].source_span)
        );
        assert_eq!(state.source(), source);
        assert!(state.pending_assets().is_empty());
    }
    assert_eq!(state.display().items(), original.items());
    assert_eq!(state.display().reading_order(), original.reading_order());
}

#[test]
fn malformed_and_numbered_pair_grids_fall_back_with_the_complete_formula() {
    for formula in [
        r"\begin{alignedat}{0}a&=b\end{alignedat}",
        r"\begin{alignedat}{129}a&=b\end{alignedat}",
        r"\begin{alignat*}{x}a&=b\end{alignat*}",
        r"\begin{alignedat}{1}a&=b&c\end{alignedat}",
        r"\begin{split}a&=b&c\end{split}",
        r"\begin{split}a&=b\end{alignedat}",
        r"\begin{alignat}{1}a&=b\end{alignat}",
    ] {
        let source = markdown(formula);
        let document = parse_markdown(&source);
        let html = render_html(&source, &Default::default()).unwrap();
        assert!(
            !html.contains("<mtable"),
            "partial formula output: {formula}"
        );
        assert!(html.contains(&formula.replace('&', "&amp;")));
        assert!(
            render_warnings(&document, &Default::default())
                .iter()
                .any(|warning| matches!(warning, RenderWarning::MathFallback { .. }))
        );
        let (_, _, warnings) =
            franken_markdown::svg::render_svg_with_diagnostics(&document, &Default::default());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "svg_math_unsupported")
        );
        let state = flow(&source, 400.0);
        assert!(paths(&state).is_empty());
        let reading = state.display().reading_order();
        assert_eq!(reading.len(), 1);
        assert_eq!(reading[0].text, formula);
    }
}

#[test]
fn pdf_fallback_keeps_the_entire_rejected_pair_grid_as_visible_text() {
    for formula in [
        r"\begin{alignedat}{0}a&=b\end{alignedat}",
        r"\begin{split}a&=b&c\end{split}",
    ] {
        let source = markdown(formula);
        let document = parse_markdown(&source);
        let options = PdfOptions::default();
        let pdf = render_pdf(&source, &options).unwrap();
        assert!(!String::from_utf8_lossy(&pdf).contains("/S /Formula "));
        let layer = franken_markdown::pdf::verification_text_layer(&document, &options).unwrap();
        assert!(
            layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .any(|run| run.text == formula)
        );
        let browser = franken_markdown::wasm::render_pdf(&source, &Default::default()).unwrap();
        assert_eq!(pdf, browser.bytes);
        assert!(
            browser
                .diagnostics
                .iter()
                .any(|warning| warning.message.contains("rendered as TeX source"))
        );
    }
}

#[test]
fn operator_attachments_and_cancellation_survive_narrow_tagged_displays() {
    let formula = r"\sideset{_a^b}{_c^d}\sum_i^n\cancelto{0}{x}\tag*{7}";
    let source = markdown(formula);
    let document = parse_markdown(&source);
    let html = render_html(&source, &HtmlOptions::default()).unwrap();
    assert_mathml_well_formed(&html);
    for element in [
        "<mmultiscripts>",
        "<mprescripts>",
        "<munderover>",
        r#"<menclose notation="updiagonalarrow">"#,
        r#"class="fmd-equation-tag""#,
    ] {
        assert_eq!(html.matches(element).count(), 1, "{element}");
    }
    let browser = franken_markdown::wasm::render_html(&source, &Default::default()).unwrap();
    assert_eq!(browser.bytes, html.as_bytes());
    assert!(render_warnings(&document, &PdfOptions::default()).is_empty());
    for width in [100.0, 420.0] {
        pdf_formula_bounds(formula, width);
    }
    let pdf = render_pdf(&source, &PdfOptions::default()).unwrap();
    let browser = franken_markdown::wasm::render_pdf(&source, &Default::default()).unwrap();
    assert_eq!(browser.bytes, pdf);
    let (svg, report, warnings) =
        franken_markdown::svg::render_svg_with_diagnostics(&document, &Default::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    // Four side scripts, one sum, two limits, x, zero and one tag.
    assert_eq!(report.glyphs_drawn, 10);
    let svg_text = String::from_utf8(svg).unwrap();
    assert_eq!(svg_text.matches("<use href=").count(), 10);
    // The drawn cancellation arrow must survive SVG export once, without clipping or loss.
    assert_eq!(
        svg_text.matches("<path d=\"M").count(),
        1,
        "SVG must emit exactly one cancellation arrow path"
    );
    for width in [160.0, 500.0] {
        let session = flow(&source, width);
        let painted = paths(&session);
        assert_eq!(painted.len(), 11, "ten glyphs and one arrow");
        assert!(painted.iter().all(|path| path.is_valid()));
        assert_eq!(session.display().reading_order()[0].text, formula);
    }
}

#[test]
fn nested_and_inline_attachments_and_parenthesized_tags_render_across_surfaces() {
    let display_formula = r"\frac{\cancelto{0}{x}}{\sideset{_a^b}{_c^d}\sum_i^n}\tag{7}";
    let inline_md = "Inline $\\sideset{_a^b}{_c^d}\\sum$ and $\\cancelto{0}{x}$ end.\n";
    let display_md = markdown(display_formula);
    let combined = format!("{inline_md}\n{display_md}");
    let doc = parse_markdown(&combined);

    let html = render_html(&combined, &HtmlOptions::default()).unwrap();
    assert_mathml_well_formed(&html);
    assert_eq!(html.matches("<mmultiscripts>").count(), 2);
    assert_eq!(html.matches("<mprescripts>").count(), 2);
    assert_eq!(
        html.matches(r#"<menclose notation="updiagonalarrow">"#)
            .count(),
        2
    );
    assert_eq!(html.matches(r#"class="fmd-equation-tag""#).count(), 1);
    assert!(html.contains("<mtext>(</mtext>") && html.contains("<mtext>)</mtext>"));
    let browser_html = franken_markdown::wasm::render_html(&combined, &Default::default()).unwrap();
    assert_eq!(browser_html.bytes, html.as_bytes());
    assert!(browser_html.diagnostics.is_empty());

    assert!(render_warnings(&doc, &PdfOptions::default()).is_empty());
    for width in [100.0, 420.0] {
        pdf_formula_bounds(display_formula, width);
    }
    let pdf = render_pdf(&combined, &PdfOptions::default()).unwrap();
    let browser_pdf = franken_markdown::wasm::render_pdf(&combined, &Default::default()).unwrap();
    assert_eq!(browser_pdf.bytes, pdf);
    assert!(browser_pdf.diagnostics.is_empty());

    let (svg_bytes, report, warnings) =
        franken_markdown::svg::render_svg_with_diagnostics(&doc, &Default::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(report.glyphs_drawn > 0);
    let svg_text = String::from_utf8(svg_bytes).unwrap();
    // Both the inline \cancelto and the display \cancelto emit one arrow path each.
    assert_eq!(svg_text.matches("<path d=\"M").count(), 2);

    // Unsupported inline \tag and undeclared corpus macro \dx stay fallback-visible with warnings.
    for bad in ["Inline $x\\tag{1}$ here.\n", "$$\n\\dx\n$$\n"] {
        let bad_doc = parse_markdown(bad);
        let bad_warnings = render_warnings(&bad_doc, &PdfOptions::default());
        assert!(
            bad_warnings
                .iter()
                .any(|w| matches!(w, RenderWarning::MathFallback { .. })),
            "expected math fallback warning for {bad:?}"
        );
    }
}
