//! Standalone multline displays share authored row placement, semantic source
//! and complete-source fallback across the native publishing renderers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::dep_invalidation::{FlowSession, FlowShapeCache, FlowShapeCacheLimits};
use franken_markdown::display::{AccessibleReadingRole, DisplayItem, DisplayPath};
use franken_markdown::flow_display::{FlowDisplayLimits, FlowLayoutOptions};
use franken_markdown::{
    Block, Document, FontFamily, HtmlOptions, Inline, PageMargins, PageSize, PdfOptions,
    RenderWarning, parse_markdown, render_html, render_html_document,
    render_html_document_to_writer, render_pdf, render_warnings,
};

const FORMULA: &str =
    r"\begin{multline*}{\color{blue}a+b}\\{\color{red}c+d}\\{\color{black}e+f}\end{multline*}";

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

fn row_bounds(paths: &[&DisplayPath], color: [f32; 4]) -> [f32; 4] {
    let row: Vec<_> = paths
        .iter()
        .filter(|path| path.fill == Some(color))
        .collect();
    assert_eq!(row.len(), 3, "every authored row retains all three glyphs");
    row.iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |[left, top, right, bottom], path| {
            [
                left.min(path.bounds.x),
                top.min(path.bounds.y),
                right.max(path.bounds.right()),
                bottom.max(path.bounds.bottom()),
            ]
        },
    )
}

#[test]
fn html_emits_width_aware_semantic_rows_without_leaking_into_inline_cache_entries() {
    let document = Document {
        blocks: vec![
            Block::MathBlock(FORMULA.into()),
            Block::Paragraph(vec![Inline::DisplayMath(FORMULA.into())]),
            Block::MathBlock(FORMULA.into()),
        ],
    };
    let options = HtmlOptions::default();
    let html = render_html_document(&document, &options).unwrap();
    assert_eq!(html.matches("<mtable width=\"100%\"").count(), 2);
    assert_eq!(
        html.matches("style=\"width:100%;border-spacing:0\"")
            .count(),
        2
    );
    assert_eq!(html.matches("<mtr>").count(), 6);
    for alignment in ["left", "center", "right"] {
        assert_eq!(
            html.matches(&format!(
                "style=\"text-align:{alignment};padding:0.15em 0\""
            ))
            .count(),
            2
        );
        assert_eq!(
            html.matches(&format!("columnalign=\"{alignment}\""))
                .count(),
            2
        );
    }
    assert!(html.contains("<span class=\"math display\">\\["));
    assert!(
        html.contains(FORMULA),
        "the refused inline formula keeps its source"
    );
    let mut streamed = Vec::new();
    render_html_document_to_writer(&document, &options, &mut streamed).unwrap();
    assert_eq!(html.as_bytes(), streamed);
    let source = markdown(FORMULA);
    let native = render_html(&source, &options).unwrap();
    let browser = franken_markdown::wasm::render_html(&source, &Default::default()).unwrap();
    assert_eq!(native.as_bytes(), browser.bytes);
    let fenced = format!("```math\n{FORMULA}\n```\n");
    assert!(
        render_html(&fenced, &options)
            .unwrap()
            .contains("<mtable width=\"100%\"")
    );
    let tagged = markdown(&format!(r"{FORMULA}\tag*{{Energy}}"));
    let html = render_html(&tagged, &options).unwrap();
    assert!(html.contains("grid-template-columns:max-content minmax(max-content,1fr) max-content"));
    assert_eq!(
        html.matches("class=\"fmd-equation-gutter\" aria-hidden=\"true\"")
            .count(),
        1
    );
    assert!(html.contains("grid-column:1;visibility:hidden"));
    assert_eq!(html.matches("class=\"fmd-equation-tag\"").count(), 1);
    let ordinary = render_html(&markdown(r"x\tag{1}"), &options).unwrap();
    assert!(ordinary.contains("grid-template-columns:1fr max-content 1fr"));
    assert!(!ordinary.contains("fmd-equation-gutter"));
}

#[test]
fn pdf_and_svg_render_complete_vector_rows_in_wide_and_narrow_columns() {
    let source = markdown(FORMULA);
    let document = parse_markdown(&source);
    for width in [90.0, 420.0] {
        let mut options = PdfOptions::default();
        options.theme.page.size = PageSize {
            name: "multline",
            width_pt: width,
            height_pt: 200.0,
        };
        options.theme.page.margins = PageMargins {
            top_pt: 20.0,
            right_pt: 20.0,
            bottom_pt: 20.0,
            left_pt: 20.0,
        };
        assert!(render_warnings(&document, &options).is_empty());
        let pdf = render_pdf(&source, &options).unwrap();
        assert_eq!(pdf, render_pdf(&source, &options).unwrap());
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/S /Formula ").count(), 1);
        let bbox: Vec<f32> = text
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
        assert_pdf_text_contains(&pdf, FORMULA);
    }
    let (bytes, report, warnings) =
        franken_markdown::svg::render_svg_with_diagnostics(&document, &Default::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(report.glyphs_drawn, 9);
    let svg = String::from_utf8(bytes).unwrap();
    assert_eq!(svg.matches("<use href=").count(), 9);
    assert!(!svg.contains("foreignObject") && !svg.contains("<text"));
}

fn assert_pdf_text_contains(pdf: &[u8], source: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if Command::new("pdftotext").arg("-v").output().is_err() {
        return;
    }
    let mut child = Command::new("pdftotext")
        .args(["-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(pdf).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(
        text.contains(source),
        "original multline source lost: {text}"
    );
}

#[test]
fn flow_reflows_authored_rows_and_restores_geometry_with_one_exact_reading_source() {
    let source = markdown(FORMULA);
    let mut state = flow(&source, 720.0);
    let original = state.display().clone();
    let mut fonts = FlowShapeCache::new(FontFamily::Sans, FlowShapeCacheLimits::default()).unwrap();
    for width in [360.0, 48.0, 720.0] {
        state
            .reflow(flow_options(width), |text, size, role, style| {
                fonts.shape(text, size, role, style)
            })
            .unwrap();
        let paths = paths(&state);
        assert_eq!(paths.len(), 9);
        assert!(
            paths
                .iter()
                .all(|path| { path.bounds.x >= -0.002 && path.bounds.right() <= width + 0.002 })
        );
        let first = row_bounds(&paths, [0.0, 0.0, 1.0, 1.0]);
        let middle = row_bounds(&paths, [1.0, 0.0, 0.0, 1.0]);
        let last = row_bounds(&paths, [0.0, 0.0, 0.0, 1.0]);
        assert!(first[3] < middle[1] && middle[3] < last[1]);
        if width >= 360.0 {
            assert!(first[0] < middle[0] && middle[0] < last[0]);
        }
        let reading = state.display().reading_order();
        assert_eq!(reading.len(), 1);
        assert_eq!(reading[0].role, AccessibleReadingRole::Math);
        assert_eq!(reading[0].text, FORMULA);
        assert!(
            paths
                .iter()
                .all(|path| path.source_span == reading[0].source_span)
        );
        assert!(state.pending_assets().is_empty());
    }
    assert_eq!(state.display().items(), original.items());
    assert_eq!(state.display().reading_order(), original.reading_order());
    let nested = format!("> $$\n> {FORMULA}\n> $$\n");
    let state = flow(&nested, 180.0);
    assert!(
        paths(&state)
            .iter()
            .all(|path| { path.bounds.x >= 16.0 && path.bounds.right() <= 180.002 })
    );
}

#[test]
fn numbered_nested_and_malformed_multlines_keep_complete_source_fallback() {
    for formula in [
        r"\begin{multline}a\\b\end{multline}",
        r"{\begin{multline*}a\\b\end{multline*}}",
        r"\begin{multline*}a&b\end{multline*}",
        r"\begin{multline*}a\\b\end{gather*}",
    ] {
        let source = markdown(formula);
        let document = parse_markdown(&source);
        let html = render_html(&source, &Default::default()).unwrap();
        assert!(!html.contains("<mtable"));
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
        assert_eq!(state.display().reading_order()[0].text, formula);
    }
}
