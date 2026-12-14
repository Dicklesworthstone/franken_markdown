//! Independent glyph geometry and logical text for directional PDF tables.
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
        table_font_size: Some(10.0),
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
fn table_cells_match_independent_harfbuzz_coordinates() {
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
        let markdown = format!("| |\n|---|\n| {source} |\n");
        let pdf = render_pdf(&markdown, &options()).unwrap();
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
        let layer = verification_text_layer(&parse_markdown(&markdown), &options()).unwrap();
        assert!(layer.pages[0].runs.iter().any(|run| run.text == source));
        count += 1;
    }
    assert_eq!(count, 7);
}

#[test]
fn mixed_cells_keep_independent_logical_text_links_and_table_tags() {
    let source =
        "| ab | fi |\n|:---|---:|\n| a **بَب** [لا](https://example.com/arabic) fi | ب 12 ab |\n";
    let options = options();
    let pdf = render_pdf(source, &options).unwrap();
    let stream = pdf_content::page_content_streams(&pdf).join("\n");
    for cell in ["a بَب لا fi", "ب 12 ab"] {
        assert_eq!(stream.matches(&actual_text(cell)).count(), 1, "{cell}");
    }
    let objects = String::from_utf8_lossy(&pdf);
    assert!(objects.contains("/URI (https://example.com/arabic)"));
    for role in ["/S /Table", "/S /TR", "/S /TH", "/S /TD", "/S /Link"] {
        assert!(objects.contains(role), "missing {role}");
    }
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    let rows: Vec<_> = layer.pages.iter().flat_map(|page| &page.runs).collect();
    let text = rows
        .iter()
        .map(|row| row.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.contains("a بَب لا fi"), "{text}");
    assert!(text.contains("ب 12 ab"), "{text}");
    assert!(rows.iter().all(|row| row.overshoot.is_none()));
}

#[test]
fn narrow_table_cells_keep_joined_clusters_marks_and_consistent_table_size() {
    for width in [36.0, 58.0, 90.0] {
        let mut options = options();
        options.theme.page.size.width_pt = 72.0 + width;
        options.theme.page.margins.left_pt = 36.0;
        options.theme.page.margins.right_pt = 36.0;
        // The existing table policy chooses one smaller size under severe
        // measure pressure, before wrapping. Keep that policy for all cells;
        // the directional wrapper must not shrink individual lines to fit.
        let ordinary = format!("| |\n|---|\n| {} |\n", "a".repeat(200));
        let control = verification_text_layer(&parse_markdown(&ordinary), &options).unwrap();
        let ordinary_rows: Vec<_> = control
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .filter(|row| row.kind == "table_row" && !row.text.is_empty())
            .collect();
        assert!(ordinary_rows.len() > 1);
        assert!(ordinary_rows.iter().all(|row| row.size == 7.5));
        for cell in ["بََ".repeat(18), "لا".repeat(24), "a بب ab لا fi ".repeat(8)] {
            let source = format!("| |\n|---|\n| {cell} |\n");
            render_pdf(&source, &options)
                .unwrap_or_else(|error| panic!("{width}: {cell}: {error}"));
            let layer = verification_text_layer(&parse_markdown(&source), &options).unwrap();
            let rows: Vec<_> = layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .filter(|row| row.kind == "table_row" && !row.text.is_empty())
                .collect();
            assert!(!rows.is_empty(), "width={width}, cell={cell}");
            if width == 36.0 {
                assert!(rows.len() > 1, "width={width}, cell={cell}");
            }
            let table_size = rows[0].size;
            assert!((7.5..=10.0).contains(&table_size));
            assert!(
                rows.iter()
                    .all(|row| row.overshoot.is_none() && row.size == table_size),
                "width={width}, cell={cell}, rows={rows:?}"
            );
            assert!(rows.iter().all(|row| !row.text.starts_with('\u{064e}')));
            assert!(
                rows.windows(2)
                    .all(|pair| !(pair[0].text.ends_with('ل') && pair[1].text.starts_with('ا')))
            );
            let retained: String = rows
                .iter()
                .flat_map(|row| row.text.chars())
                .filter(|&ch| ch != ' ')
                .collect();
            assert_eq!(
                retained,
                cell.chars().filter(|&ch| ch != ' ').collect::<String>()
            );
        }
    }
}

#[test]
fn shaped_headers_repeat_across_pages_with_identical_emit_modes() {
    let mut options = options();
    options.theme.page.size.height_pt = 180.0;
    options.theme.page.margins.top_pt = 36.0;
    options.theme.page.margins.bottom_pt = 36.0;
    let source = format!("| (بَب) | ab |\n|---|---|\n{}", "| لا | fi |\n".repeat(24));
    let document = parse_markdown(&source);
    let pdf = franken_markdown::render_pdf_document(&document, &options).unwrap();
    for emit in [PdfEmitOptions::default(), PdfEmitOptions::monolithic()] {
        assert_eq!(
            pdf,
            franken_markdown::render_pdf_document_emitted(&document, &options, emit).unwrap()
        );
    }
    assert_eq!(
        pdf,
        franken_markdown::render_pdf_document(&document, &options).unwrap()
    );
    let streams = pdf_content::page_content_streams(&pdf);
    assert!(streams.len() >= 3);
    // Repeated headers retain the same five independently qualified glyphs,
    // but remain artifacts instead of duplicating the logical reading text.
    assert_eq!(streams.join("\n").matches(&actual_text("(بَب)")).count(), 1);
    let relative = |stream: &str| {
        let mut header: Vec<_> = paints(stream).into_iter().take(5).collect();
        assert_eq!(header.len(), 5);
        let x = header.iter().map(|glyph| glyph.1).reduce(f32::min).unwrap();
        let y = header.iter().map(|glyph| glyph.2).reduce(f32::min).unwrap();
        for glyph in &mut header {
            glyph.1 -= x;
            glyph.2 -= y;
        }
        header
    };
    let expected = relative(&streams[0]);
    for (page, stream) in streams.iter().enumerate() {
        for (actual, expected) in relative(stream).iter().zip(&expected) {
            assert_eq!(actual.0, expected.0);
            assert!((actual.1 - expected.1).abs() < 0.02);
            assert!((actual.2 - expected.2).abs() < 0.02);
        }
        if page > 0 {
            assert!(stream.contains("/Subtype /Header"));
        }
        let mut depth = 0;
        for operation in pdf_content::operations(stream) {
            match operation.operator {
                "BDC" | "BMC" => depth += 1,
                "EMC" => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0, "marked-content wrappers must stay balanced");
        }
        assert_eq!(depth, 0);
    }
    assert_eq!(streams.join("\n").matches(&actual_text("لا")).count(), 24);
}

#[test]
fn directional_cells_keep_strict_shaping_admission_and_verification_parity() {
    for cell in [
        "a\u{2067}ب\u{2069}",
        "ب\u{05d0}",
        "ع",
        "[ل](https://example.com)ا",
        "ب**ب**",
        "ب $a$",
    ] {
        let source = format!("| ab |\n|---|\n| {cell} |\n");
        let options = options();
        let publication = render_pdf(&source, &options).unwrap_err().to_string();
        let verification = franken_markdown::pdf::verification_text_layer_result(
            &parse_markdown(&source),
            &options,
        )
        .unwrap_err()
        .to_string();
        assert!(
            publication.contains("PDF bidirectional text"),
            "{cell}: {publication}"
        );
        assert!(
            verification.contains("PDF bidirectional text"),
            "{cell}: {verification}"
        );
    }
    let error = render_pdf("| ab |\n|---|\n| ب |\n", &PdfOptions::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("PDF bidirectional text"), "{error}");
}

#[test]
fn ordinary_tables_keep_the_legacy_text_path() {
    let source = "| Name | Value |\n|---|---:|\n| Latin fi | 12.34 |\n| Ω Привет 中文 | 56.78 |\n";
    let options = PdfOptions::default();
    let pdf = render_pdf(source, &options).unwrap();
    assert!(
        pdf_content::page_content_streams(&pdf)
            .iter()
            .all(|stream| !stream.contains("/ActualText"))
    );
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    let text = layer
        .pages
        .iter()
        .flat_map(|page| &page.runs)
        .map(|run| run.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.contains("Latin fi") && text.contains("Ω Привет 中文"));
}

#[test]
fn html_spanning_cells_preserve_grid_layout_and_logical_source() {
    let source = "<table><tr><th>ab</th><th>fi</th></tr><tr><td rowspan=\"2\">بَب لا</td><td>ab</td></tr><tr><td>fi</td></tr><tr><td colspan=\"2\">ب 12 ab</td></tr></table>";
    let mut options = options();
    options.theme.page.baseline_grid =
        Some(franken_markdown::BaselineGrid::from_points(13.0).unwrap());
    let pdf = render_pdf(source, &options).unwrap();
    let objects = String::from_utf8_lossy(&pdf);
    assert!(objects.contains("/RowSpan 2"));
    assert!(objects.contains("/ColSpan 2"));
    let stream = pdf_content::page_content_streams(&pdf).join("\n");
    for cell in ["بَب لا", "ب 12 ab"] {
        assert_eq!(stream.matches(&actual_text(cell)).count(), 1, "{cell}");
    }
    let layer = verification_text_layer(&parse_markdown(source), &options).unwrap();
    assert!(
        layer
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .all(|run| run.overshoot.is_none())
    );
}
