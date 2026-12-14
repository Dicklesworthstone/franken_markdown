//! Running titles use final contextual glyphs while remaining pagination artifacts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::{
    FontAssets, PdfEmitOptions, PdfOptions, PdfRunningContent, parse_markdown, render_pdf,
    render_pdf_document_emitted,
};
use std::collections::BTreeSet;

const FONT: &[u8] = include_bytes!("../fmd-font/fonts/test-bidi/FmdBidi.ttf");
const SIZE: f32 = 9.0;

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
        base_font_size: Some(11.0),
        ragged_right: true,
        ..PdfOptions::default()
    }
}

fn band<'a>(stream: &'a str, kind: &str) -> Option<&'a str> {
    let marker = format!("/Artifact <</Type /Pagination /Subtype /{kind}>> BDC\n");
    let rest = stream.split_once(&marker)?.1;
    Some(rest.split("/Artifact <</Type /Pagination").next().unwrap())
}

fn actual_text(text: &str) -> String {
    let mut hex = String::from("/ActualText <FEFF");
    for unit in text.encode_utf16() {
        use std::fmt::Write;
        write!(hex, "{unit:04X}").unwrap();
    }
    hex.push('>');
    hex
}

fn logical_texts(content: &str) -> Vec<String> {
    pdf_content::operations(content)
        .into_iter()
        .filter(|op| op.operator == "BDC")
        .filter_map(|op| {
            let at = op
                .operands
                .iter()
                .position(|value| *value == "/ActualText")?;
            let value = op.operands[at + 1];
            Some(
                if let Some(hex) = value
                    .strip_prefix("<FEFF")
                    .and_then(|v| v.strip_suffix('>'))
                {
                    let units = hex
                        .as_bytes()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|unit| {
                            u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap()
                        })
                        .collect::<Vec<_>>();
                    String::from_utf16(&units).unwrap()
                } else {
                    let raw = value.strip_prefix('(').unwrap().strip_suffix(')').unwrap();
                    let mut chars = raw.chars();
                    let mut text = String::new();
                    while let Some(ch) = chars.next() {
                        text.push(if ch == '\\' {
                            chars.next().unwrap()
                        } else {
                            ch
                        });
                    }
                    text
                },
            )
        })
        .collect()
}

fn paints(stream: &str) -> Vec<(Vec<u16>, f32, f32)> {
    let mut matrix = [0.0; 6];
    let mut result = Vec::new();
    for operation in pdf_content::operations(stream) {
        if operation.operator == "Tm" {
            matrix = std::array::from_fn(|index| operation.operands[index].parse().unwrap());
        } else if matches!(operation.operator, "Tj" | "TJ") {
            result.push((pdf_content::glyph_ids(&operation), matrix[4], matrix[5]));
        }
    }
    result
}

#[test]
fn running_marks_mirrors_and_numbers_match_independent_harfbuzz_coordinates() {
    let font = franken_markdown::text::Font::parse_static(FONT).unwrap();
    let mut checked = 0;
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
            .map(|glyph| {
                glyph
                    .split(',')
                    .map(|value| value.parse().unwrap())
                    .collect()
            })
            .collect();
        let mut keep: BTreeSet<u16> = source.chars().map(|ch| font.glyph_index(ch)).collect();
        keep.insert(0);
        keep.extend(records.iter().map(|glyph| glyph[0] as u16));
        let keep: Vec<_> = keep.into_iter().collect();
        let mut pen = 0.0;
        let mut expected = Vec::new();
        for glyph in records {
            let cid = keep.binary_search(&(glyph[0] as u16)).unwrap() as u16;
            expected.push((
                vec![cid],
                pen + glyph[5] as f32 * SIZE / 1000.0,
                glyph[6] as f32 * SIZE / 1000.0,
            ));
            pen += glyph[3] as f32 * SIZE / 1000.0;
        }
        let mut opts = options();
        opts.running.header.left = Some(source.into());
        let pdf = render_pdf("", &opts).unwrap();
        let streams = pdf_content::page_content_streams(&pdf);
        assert_eq!(streams.len(), 1);
        let header = band(&streams[0], "Header").unwrap();
        assert_eq!(header.matches(&actual_text(source)).count(), 1);
        let mut actual = paints(header);
        assert_eq!(actual.len(), expected.len(), "{source}");
        let x = actual.iter().map(|(_, x, _)| *x).reduce(f32::min).unwrap();
        let y = actual.iter().map(|(_, _, y)| *y).reduce(f32::min).unwrap();
        for (_, px, py) in &mut actual {
            *px -= x;
            *py -= y;
        }
        actual.sort_by(|a, b| a.0.cmp(&b.0));
        expected.sort_by(|a, b| a.0.cmp(&b.0));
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
        checked += 1;
    }
    assert_eq!(checked, 7);
}

#[test]
fn directional_slots_keep_physical_alignment() {
    let mut opts = options();
    opts.theme.page.size.width_pt = 300.0;
    opts.theme.page.margins.left_pt = 43.0;
    opts.theme.page.margins.right_pt = 57.0;
    opts.running.header.left = Some("[ب]".into());
    opts.running.header.center = Some("{ب}".into());
    opts.running.header.right = Some("(بَب)".into());
    let pdf = render_pdf("", &opts).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    let header = band(&streams[0], "Header").unwrap();
    // Advances are independently saved HarfBuzz values in the fixture above.
    for (source, x) in [
        ("[ب]", 43.0),
        (
            "{ب}",
            43.0 + (200.0 - (360.0 + 500.0 + 400.0) * SIZE / 1000.0) / 2.0,
        ),
        (
            "(بَب)",
            243.0 - (380.0 + 500.0 + 500.0 + 400.0) * SIZE / 1000.0,
        ),
    ] {
        let slot = header.split_once(&actual_text(source)).unwrap().1;
        let slot = slot.split("EMC").next().unwrap();
        let actual = paints(&format!("/Span << {}{slot}EMC\n", actual_text(source)))
            .iter()
            .map(|(_, x, _)| *x)
            .reduce(f32::min)
            .unwrap();
        assert!((actual - x).abs() < 0.015, "{source}: {actual} != {x}");
    }
}

#[test]
fn running_templates_expand_each_page_and_keep_artifacts_out_of_reading_order() {
    let mut opts = options();
    opts.theme.page.size.height_pt = 220.0;
    opts.theme.page.margins.top_pt = 48.0;
    opts.theme.page.margins.bottom_pt = 48.0;
    opts.title = Some("بَب".into());
    opts.author = Some("لا".into());
    opts.running.header.left = Some("{title}".into());
    opts.running.header.center = Some("ب {page}/{pages}".into());
    opts.running.header.right = Some("{author}".into());
    opts.running.footer.left = Some("{chapter}".into());
    opts.running.footer.right = Some("{section}".into());
    let source = format!("# بَب\n\n{}", "ab ab ab ab ab ab\n\n".repeat(24));
    let pdf = render_pdf(&source, &opts).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    assert!(streams.len() > 2);
    for (index, stream) in streams.iter().enumerate() {
        assert_eq!(
            logical_texts(band(stream, "Header").unwrap()),
            [
                "بَب".to_owned(),
                format!("ب {}/{}", index + 1, streams.len()),
                "لا".to_owned()
            ],
        );
        assert_eq!(logical_texts(band(stream, "Footer").unwrap()), ["بَب", "بَب"]);
        assert_eq!(
            stream.matches(" BDC").count() + stream.matches(" BMC").count(),
            stream.matches("EMC").count()
        );
    }
    let plain = render_pdf(
        &source,
        &PdfOptions {
            running: PdfRunningContent::default(),
            ..opts.clone()
        },
    )
    .unwrap();
    assert_eq!(
        pdf_content::page_content_streams(&plain).len(),
        streams.len()
    );
    let text = String::from_utf8_lossy(&pdf);
    let plain_text = String::from_utf8_lossy(&plain);
    assert_eq!(
        text.matches("/StructElem").count(),
        plain_text.matches("/StructElem").count()
    );
    assert_eq!(
        text.matches("/MCID").count(),
        plain_text.matches("/MCID").count()
    );
    let doc = parse_markdown(&source);
    assert_eq!(
        pdf,
        render_pdf_document_emitted(&doc, &opts, PdfEmitOptions::monolithic()).unwrap()
    );
    assert_eq!(pdf, render_pdf(&source, &opts).unwrap());
    opts.running.skip_first_page = true;
    let skipped = render_pdf(&source, &opts).unwrap();
    let skipped = pdf_content::page_content_streams(&skipped);
    assert!(band(&skipped[0], "Header").is_none());
    assert!(band(&skipped[0], "Footer").is_none());
    assert_eq!(
        logical_texts(band(&skipped[1], "Header").unwrap())[1],
        format!("ب 2/{}", streams.len())
    );
}

#[test]
fn running_truncation_preserves_ligatures_and_marks_and_places_rtl_ellipsis_on_the_left() {
    let mut opts = options();
    opts.theme.page.size.width_pt = 144.0;
    opts.theme.page.margins.left_pt = 42.0;
    opts.theme.page.margins.right_pt = 42.0;
    let cluster = "لَاَ";
    let source = cluster.repeat(120);
    opts.running.header.right = Some(source.clone());
    let pdf = render_pdf("", &opts).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    let header = band(&streams[0], "Header").unwrap();
    let logical = logical_texts(header);
    assert_eq!(logical.len(), 1);
    let prefix = logical[0].strip_suffix("...").unwrap();
    assert!(!prefix.is_empty());
    assert!(source.starts_with(prefix) && prefix.len() < source.len());
    assert_eq!(
        prefix.len() % cluster.len(),
        0,
        "a shaped mark or lam-alef cluster was split"
    );
    let painted = paints(header);
    let tail = painted.last().unwrap();
    assert_eq!(
        tail.0.len(),
        3,
        "generated ASCII ellipsis keeps its existing face policy"
    );
    assert!(
        painted[..painted.len() - 1]
            .iter()
            .all(|(_, x, _)| *x > tail.1)
    );
    assert!(
        painted
            .iter()
            .all(|(glyphs, x, _)| glyphs.iter().all(|gid| *gid != 0) && *x >= 42.0 && *x < 102.0)
    );
}

#[test]
fn truncating_the_first_strong_character_keeps_the_original_paragraph_direction() {
    let mut opts = options();
    opts.theme.page.size.width_pt = 144.0;
    opts.theme.page.margins.left_pt = 42.0;
    opts.theme.page.margins.right_pt = 42.0;
    // The Arabic letter sets the full title's base direction. Fitting leaves
    // only neutral punctuation, which must keep that direction after shaping.
    opts.running.header.left = Some(format!("{}ب", "() ".repeat(120)));
    let pdf = render_pdf("", &opts).unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    let header = band(&streams[0], "Header").unwrap();
    let logical = logical_texts(header);
    assert_eq!(logical.len(), 1);
    let prefix = logical[0].strip_suffix("...").unwrap();
    assert!(prefix.starts_with("()") && prefix.is_ascii());
    let painted = paints(header);
    let ellipsis = painted.last().unwrap();
    assert_eq!(ellipsis.0.len(), 3);
    assert!(painted[0].1 > painted[painted.len() - 2].1);
    assert!(
        painted[..painted.len() - 1]
            .iter()
            .all(|(_, x, _)| *x > ellipsis.1)
    );
}

#[test]
fn unsupported_running_text_is_rejected_even_in_a_truncated_suffix() {
    for source in ["a\u{202e}b", "ب\u{2067}a", "aאb", "ب\u{200d}ب", "a б ب"] {
        let mut opts = options();
        opts.running.header.left = Some(format!("{} {source}", "ab ".repeat(300)));
        let error = render_pdf("ab", &opts).unwrap_err().to_string();
        assert!(
            error.contains("PDF bidirectional text"),
            "{source:?}: {error}"
        );
    }
    let mut missing = PdfOptions::default();
    missing.running.header.left = Some("ب".into());
    assert!(
        render_pdf("ab", &missing).is_err(),
        "a missing Arabic font must not silently fall back"
    );
}
