//! Actual PDF glyph operators, source extraction and link ownership for the
//! bounded native Arabic/Latin paragraph adapter.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::pdf::{PdfEmitOptions, verification_text_layer};
use franken_markdown::{FontAssets, PdfOptions, parse_markdown, render_pdf};
use std::collections::BTreeSet;

const FONT: &[u8] = include_bytes!("../fmd-font/fonts/test-bidi/FmdBidi.ttf");

fn options() -> PdfOptions {
    PdfOptions {
        font_assets: FontAssets {
            body_regular: Some(FONT.to_vec()),
            body_bold: Some(FONT.to_vec()),
            body_italic: Some(FONT.to_vec()),
            body_bold_italic: Some(FONT.to_vec()),
            mono_regular: Some(FONT.to_vec()),
            ..FontAssets::default()
        },
        base_font_size: Some(10.0),
        ragged_right: true,
        ..PdfOptions::default()
    }
}

fn actual_text(text: &str) -> String {
    if text.is_ascii() {
        return format!(
            "/ActualText ({})",
            text.replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)")
        );
    }
    let mut hex = String::from("/ActualText <FEFF");
    for unit in text.encode_utf16() {
        use std::fmt::Write;
        write!(hex, "{unit:04X}").unwrap();
    }
    hex.push('>');
    hex
}

fn paints(stream: &str) -> Vec<(u16, f32, f32)> {
    let mut matrix = [0.0; 6];
    let mut result = Vec::new();
    for operation in pdf_content::operations(stream) {
        if operation.operator == "Tm" {
            matrix = std::array::from_fn(|index| operation.operands[index].parse().unwrap());
        } else if operation.operator == "Tj" {
            let ids = pdf_content::glyph_ids(&operation);
            assert_eq!(
                ids.len(),
                1,
                "positioned glyphs have individual absolute matrices"
            );
            result.push((ids[0], matrix[4], matrix[5]));
        }
    }
    result
}

#[test]
fn painted_arabic_marks_mirrors_and_numbers_match_independent_harfbuzz_coordinates() {
    let font = franken_markdown::text::Font::parse_static(FONT).unwrap();
    let mut count = 0;
    for row in include_str!("../fmd-font/fonts/test-bidi/harfbuzz-reference.tsv")
        .lines()
        .filter(|row| !row.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let source = fields[2];
        if !source
            .chars()
            .any(|ch| ('\u{0620}'..='\u{0669}').contains(&ch))
        {
            continue;
        }
        let records: Vec<Vec<i32>> = fields[3]
            .split(';')
            .map(|glyph| glyph.split(',').map(|v| v.parse().unwrap()).collect())
            .collect();
        // The embedding contract retains .notdef, source cmap glyphs and the
        // independently expected shaping glyphs in ascending original-GID order.
        let mut keep: BTreeSet<u16> = source.chars().map(|ch| font.glyph_index(ch)).collect();
        keep.insert(0);
        keep.extend(records.iter().map(|glyph| glyph[0] as u16));
        let keep: Vec<_> = keep.into_iter().collect();
        let mut pen = 0.0;
        let mut expected = Vec::new();
        for glyph in records {
            let cid = keep.binary_search(&(glyph[0] as u16)).unwrap() as u16;
            expected.push((cid, pen + glyph[5] as f32 / 100.0, glyph[6] as f32 / 100.0));
            pen += glyph[3] as f32 / 100.0;
        }
        let pdf = render_pdf(source, &options()).unwrap();
        let streams = pdf_content::page_content_streams(&pdf);
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].matches(&actual_text(source)).count(), 1);
        let mut actual = paints(&streams[0]);
        assert_eq!(actual.len(), expected.len(), "{source}");
        let x = actual.iter().map(|(_, x, _)| *x).reduce(f32::min).unwrap();
        let y = actual.iter().map(|(_, _, y)| *y).reduce(f32::min).unwrap();
        for (_, px, py) in &mut actual {
            *px -= x;
            *py -= y;
        }
        actual.sort_by_key(|(gid, _, _)| *gid);
        expected.sort_by_key(|(gid, _, _)| *gid);
        for (actual, expected) in actual.iter().zip(expected) {
            assert_eq!(actual.0, expected.0, "{source}");
            assert!(
                (actual.1 - expected.1).abs() < 0.015,
                "{source}: {actual:?} != {expected:?}"
            );
            assert!(
                (actual.2 - expected.2).abs() < 0.015,
                "{source}: {actual:?} != {expected:?}"
            );
        }
        let layer = verification_text_layer(&parse_markdown(source), &options()).unwrap();
        assert_eq!(layer.pages[0].runs[0].text, source);
        count += 1;
    }
    assert_eq!(count, 7);
}

#[test]
fn styled_mixed_lines_keep_logical_source_and_real_link_annotations() {
    let source = "a **بَب** [لا](https://example.com/arabic) fi";
    let options = options();
    let pdf = render_pdf(source, &options).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    assert_eq!(streams[0].matches(&actual_text("a بَب لا fi")).count(), 1);
    assert!(String::from_utf8_lossy(&pdf).contains("/URI (https://example.com/arabic)"));
    assert!(String::from_utf8_lossy(&pdf).contains("/S /Link"));
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    assert_eq!(layer.pages[0].runs[0].text, "a بَب لا fi");
    assert!(layer.pages[0].runs[0].overshoot.is_none());
}

#[test]
fn wrapped_source_and_forced_breaks_retain_paragraph_direction() {
    let mut options = options();
    options.theme.page.size.width_pt = 144.0;
    options.theme.page.margins.left_pt = 36.0;
    options.theme.page.margins.right_pt = 36.0;
    let source = "ب  \n12 ab\n\nب (ab ab ab ab ab ab ab ab ab ab) 12 ab";
    let pdf = render_pdf(source, &options).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    let stream = streams.join("\n");
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    let rows: Vec<_> = layer
        .pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|row| row.kind == "paragraph")
        .collect();
    assert!(rows.len() >= 4);
    assert_eq!(rows[0].text, "ب");
    assert_eq!(rows[1].text, "12 ab");
    assert!(
        rows.iter()
            .all(|row| row.overshoot.is_none() && row.size == 10.0)
    );
    // An RTL paragraph's second explicit line begins with LTR numbers in
    // logical order, but its Latin word is visually left of those numbers.
    // The source is retained once around all spatially reordered clusters.
    let marker = format!("/Span << {} >> BDC\n", actual_text("12 ab"));
    let second = stream.split(&marker).nth(1).unwrap();
    let second = second.split("/Span << /ActualText").next().unwrap();
    let glyphs = paints(second);
    assert!(glyphs.len() >= 5);
    assert!(
        glyphs[0].1 > glyphs[3].1,
        "digits must follow the Latin word visually"
    );
}

#[test]
fn directional_layout_is_deterministic_across_physical_pages_and_emit_modes() {
    let mut options = options();
    options.theme.page.size.height_pt = 180.0;
    options.theme.page.margins.top_pt = 36.0;
    options.theme.page.margins.bottom_pt = 36.0;
    let source = "# بَب\n\na (بَب ١٢.٣) fi\n\n- بب ab لا\n\n> a بَب fi\n".repeat(4);
    let doc = parse_markdown(&source);
    let ordinary = franken_markdown::render_pdf_document(&doc, &options).unwrap();
    let streamed =
        franken_markdown::render_pdf_document_emitted(&doc, &options, PdfEmitOptions::default())
            .unwrap();
    let whole =
        franken_markdown::render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic())
            .unwrap();
    assert_eq!(ordinary, streamed);
    assert_eq!(ordinary, whole);
    assert_eq!(
        ordinary,
        franken_markdown::render_pdf_document(&doc, &options).unwrap()
    );
    let streams = pdf_content::page_content_streams(&ordinary);
    assert!(streams.len() >= 3);
    let stream = streams.join("\n");
    assert!(stream.contains(&actual_text("a (بَب ١٢.٣) fi")));
    assert!(String::from_utf8_lossy(&ordinary).contains("/S /LBody"));
}

#[test]
fn narrow_rows_keep_complete_clusters_and_font_size() {
    for measure in [8.0, 12.0, 20.0, 31.0, 48.0, 72.0, 100.0] {
        let mut options = options();
        options.theme.page.size.width_pt = 72.0 + measure;
        options.theme.page.margins.left_pt = 36.0;
        options.theme.page.margins.right_pt = 36.0;
        for source in [
            "بَ".repeat(12),
            "بََ".repeat(12),
            "بَََ".repeat(12),
            "لا".repeat(12),
            "بلا".repeat(12),
            "a بب ab لا fi ".repeat(6),
        ] {
            render_pdf(&source, &options)
                .unwrap_or_else(|error| panic!("{measure}: {source}: {error}"));
            let layer = verification_text_layer(&parse_markdown(&source), &options).unwrap();
            let rows: Vec<_> = layer.pages.iter().flat_map(|page| &page.runs).collect();
            assert!(
                rows.iter()
                    .all(|row| row.overshoot.is_none() && row.size == 10.0)
            );
            assert!(rows.iter().all(|row| !row.text.starts_with('\u{064e}')));
            assert!(
                rows.windows(2)
                    .all(|rows| !(rows[0].text.ends_with('ل') && rows[1].text.starts_with('ا'))),
                "lam–alef must remain one retained shaping cluster"
            );
            let retained: String = rows
                .iter()
                .flat_map(|row| row.text.chars())
                .filter(|&ch| ch != ' ')
                .collect();
            assert_eq!(
                retained,
                source.chars().filter(|&ch| ch != ' ').collect::<String>()
            );
        }
    }
}

#[test]
fn authored_hard_break_keeps_natural_spacing_when_justification_is_enabled() {
    let source = "ب ab ab  \nب";
    let mut ragged = options();
    ragged.theme.page.size.width_pt = 113.0;
    ragged.theme.page.margins.left_pt = 36.0;
    ragged.theme.page.margins.right_pt = 36.0;
    let mut justified = ragged.clone();
    justified.ragged_right = false;
    let ragged_pdf = render_pdf(source, &ragged).unwrap();
    let justified_pdf = render_pdf(source, &justified).unwrap();
    pdf_content::assert_same_paint(&ragged_pdf, &justified_pdf);
}

#[test]
fn unsupported_controls_missing_glyphs_and_cross_style_clusters_refuse_publication() {
    for source in [
        "a\u{2067}ب\u{2069}",
        "ب\u{05d0}",
        "ب\u{0640}\u{200d}ب",
        "ع",
        "[ل](https://example.com)ا",
        "ب**ب**",
        "\u{fb1d}",
        "\u{fb50}",
        "\u{fe8f}",
        "\u{10800}",
        "\u{1e900}",
        "\u{1ec71}",
        "\u{1ee00}",
        "a\u{206a}b",
    ] {
        let error = render_pdf(source, &options()).unwrap_err().to_string();
        assert!(
            error.contains("PDF bidirectional text"),
            "{source}: {error}"
        );
    }
    let too_long = "ب".repeat(65_537);
    let error = render_pdf(&too_long, &options()).unwrap_err().to_string();
    assert!(error.contains("budget"), "{error}");
}

#[test]
fn unadapted_tables_code_running_content_and_svg_fail_before_publication() {
    let mut cases = vec![
        ("| ab | fi |\n|---|---|\n| ب | ab |".to_owned(), options()),
        ("```\nب\n```".to_owned(), options()),
    ];
    let mut running = options();
    running.running.header.left = Some("ب".into());
    cases.push(("ab".into(), running));
    let mut svg = options();
    svg.image_assets.push(franken_markdown::PdfImageAsset {
        destination: "bidi.svg".into(),
        bytes: "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'><text x='10' y='30' font-size='10'>ب</text></svg>".as_bytes().to_vec(),
    });
    cases.push(("![ab](bidi.svg)".into(), svg.clone()));
    cases.push(("a ![ab](bidi.svg) b".into(), svg.clone()));
    svg.running.header.image = Some(franken_markdown::PdfRunningImage {
        dest: "bidi.svg".into(),
        position: franken_markdown::PdfRunningImagePosition::Left,
        height_pt: Some(20),
    });
    cases.push(("ab".into(), svg));
    for (source, options) in cases {
        let document = parse_markdown(&source);
        let publication = render_pdf(&source, &options).unwrap_err().to_string();
        let verification =
            franken_markdown::pdf::verification_text_layer_result(&document, &options)
                .unwrap_err()
                .to_string();
        assert!(
            publication.contains("PDF bidirectional text"),
            "{source}: {publication}"
        );
        assert!(
            verification.contains("PDF bidirectional text"),
            "{source}: {verification}"
        );
    }
}

#[test]
fn ordinary_latin_greek_cyrillic_and_cjk_keep_the_legacy_text_path() {
    let source = "Latin fi ﬀ Ω Привет 中文";
    let options = PdfOptions::default();
    let pdf = render_pdf(source, &options).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    assert!(streams.iter().all(|stream| !stream.contains("/ActualText")));
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    assert_eq!(layer.pages[0].runs[0].text, source);
    assert!(layer.pages[0].runs[0].overshoot.is_none());
}
