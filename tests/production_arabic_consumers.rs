//! Production Arabic reaches Flow and PDF with independent HarfBuzz geometry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::dep_invalidation::{BidirectionalFlowSession, FlowAssetReuse};
use franken_markdown::display::{DisplayItem, DisplayTextRun};
use franken_markdown::flow_display::{
    FlowDisplayLimits, FlowInlineStyle, FlowLayoutOptions, FlowShapingContext, FlowTextRole,
    ResumableFlowDisplay,
};
use franken_markdown::pdf::verification_text_layer;
use franken_markdown::text::shaping::{ShapeBudget, ShapeOptions};
use franken_markdown::text::{
    Direction, Font, FontId, FontOrigin, OwnedTextRun, TextRunContext, TextRunMetrics,
};
use franken_markdown::{FontAssets, PdfOptions, Profile, SourceSpan, parse_markdown, render_pdf};

const FACES: &[(&[u8], &str)] = &[
    (
        include_bytes!("../fmd-font/fonts/test-noto-kufi/NotoKufiArabic-Regular.ttf"),
        include_str!("../fmd-font/fonts/test-noto-kufi/harfbuzz-reference.tsv"),
    ),
    (
        include_bytes!("../fmd-font/fonts/test-noto-naskh/NotoNaskhArabic-Regular.ttf"),
        include_str!("../fmd-font/fonts/test-noto-naskh/harfbuzz-reference.tsv"),
    ),
];
const SIZE: f32 = 10.0;

struct Reference {
    name: &'static str,
    source: &'static str,
    glyphs: Vec<[i32; 7]>,
}

fn references(reference: &'static str) -> Vec<Reference> {
    let mut cases = Vec::new();
    for row in reference.lines().filter(|row| !row.starts_with('#')) {
        let fields: Vec<_> = row.split('\t').collect();
        if !matches!(
            fields[0],
            "salutation_word"
                | "base_fatha"
                | "lam_alef_two_marks"
                | "mark_before_joined_ligature"
                | "mark_after_joined_ligature"
                | "joined_ligature_both_components"
                | "upper_lower_filtering"
                | "shadda_then_fatha"
                | "marked_words"
        ) {
            continue;
        }
        assert_eq!((fields[1], fields[2]), ("arab", "rtl"));
        cases.push(Reference {
            name: fields[0],
            source: fields[3],
            glyphs: fields[4]
                .split(';')
                .map(|record| {
                    record
                        .split(',')
                        .map(|value| value.parse().unwrap())
                        .collect::<Vec<_>>()
                        .try_into()
                        .unwrap()
                })
                .collect(),
        });
    }
    assert_eq!(cases.len(), 9);
    cases
}

fn near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 0.02,
        "{label}: {actual} != {expected}"
    );
}

fn options(width: f32) -> FlowLayoutOptions {
    FlowLayoutOptions {
        viewport_width: width,
        body_size: SIZE,
        code_size: SIZE,
        ..Default::default()
    }
}

fn shaper(
    font: &Font,
    font_id: FontId,
) -> impl FnMut(
    &str,
    f32,
    FlowTextRole,
    FlowInlineStyle,
    FlowShapingContext,
) -> Result<OwnedTextRun, String>
+ '_ {
    let mut budget = ShapeBudget::new();
    move |source, size, _role, _style, context| {
        let shaped = font
            .shape_budgeted(
                source,
                &ShapeOptions {
                    script: context.script,
                    direction: context.direction,
                    ..Default::default()
                },
                &mut budget,
            )
            .map_err(|error| error.to_string())?;
        let scale = size / f32::from(font.units_per_em);
        let mut run = OwnedTextRun::from_shaped_run(
            TextRunContext {
                font_id,
                font_size: size,
                script: context.script,
                language: *b"dflt",
                direction: context.direction,
                font_origin: FontOrigin::BundledFace,
            },
            &shaped,
            scale,
        )?;
        run.vertical_metrics = Some(TextRunMetrics {
            ascent: f32::from(font.ascent) * scale,
            descent: -f32::from(font.descent) * scale,
        });
        Ok(run)
    }
}

fn texts(items: &[DisplayItem]) -> Vec<&DisplayTextRun> {
    items
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Text(text) => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn production_arabic_flow_retains_oracle_glyphs_marks_clusters_and_widths() {
    for &(bytes, oracle) in FACES {
        let font = Font::parse_static(bytes).unwrap();
        let id = FontId::from_font_data(bytes);
        assert_eq!(font.units_per_em, 1000);
        for case in references(oracle) {
            let mut engine = ResumableFlowDisplay::new(case.source, 1);
            engine.process_all().unwrap();
            let display = engine
                .to_bidirectional_display_list(
                    options(300.0),
                    Direction::RightToLeft,
                    shaper(&font, id),
                )
                .unwrap();
            let parts = texts(display.items());
            assert_eq!(parts.len(), 1, "{}", case.name);
            let text = parts[0];
            let run = text.font_run.as_ref().unwrap();
            assert_eq!(text.text, case.source);
            assert_eq!(run.logical_text, case.source);
            assert_eq!(text.source_span.slice(case.source), Some(case.source));
            assert!(text.baseline_y.is_some());
            assert_eq!(run.context.direction, Direction::RightToLeft);
            assert_eq!(run.glyphs.len(), case.glyphs.len(), "{}", case.name);
            let mut expected_width = 0.0;
            for (glyph, expected) in run.glyphs.iter().zip(&case.glyphs) {
                assert_eq!(i32::from(glyph.glyph_id), expected[0], "{}", case.name);
                let cluster = &run.clusters[glyph.cluster_index];
                assert_eq!(
                    cluster.byte_range,
                    expected[1] as usize..expected[2] as usize,
                    "{}",
                    case.name
                );
                assert_eq!(
                    cluster.utf16_range,
                    case.source[..expected[1] as usize].encode_utf16().count()
                        ..case.source[..expected[2] as usize].encode_utf16().count()
                );
                near(
                    glyph.x_advance,
                    expected[3] as f32 * SIZE / 1000.0,
                    case.name,
                );
                near(
                    glyph.y_advance,
                    expected[4] as f32 * SIZE / 1000.0,
                    case.name,
                );
                near(
                    glyph.x_offset,
                    expected[5] as f32 * SIZE / 1000.0,
                    case.name,
                );
                near(
                    glyph.y_offset,
                    expected[6] as f32 * SIZE / 1000.0,
                    case.name,
                );
                expected_width += expected[3] as f32 * SIZE / 1000.0;
            }
            near(text.bounds.width, expected_width, case.name);
            assert_eq!(display.reading_order()[0].text, case.source);
        }
    }
}

fn pdf_options(font: &[u8]) -> PdfOptions {
    PdfOptions {
        font_assets: FontAssets {
            body_regular: Some(font.to_vec()),
            body_bold: Some(font.to_vec()),
            body_italic: Some(font.to_vec()),
            body_bold_italic: Some(font.to_vec()),
            mono_regular: Some(font.to_vec()),
            ..Default::default()
        },
        base_font_size: Some(SIZE),
        ragged_right: true,
        ..Default::default()
    }
}

fn actual_text(source: &str) -> String {
    use std::fmt::Write;
    let mut value = String::from("/ActualText <FEFF");
    for unit in source.encode_utf16() {
        write!(value, "{unit:04X}").unwrap();
    }
    value.push('>');
    value
}

fn normalized(mut positions: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let x = positions.iter().map(|p| p.0).reduce(f32::min).unwrap();
    let y = positions.iter().map(|p| p.1).reduce(f32::min).unwrap();
    for position in &mut positions {
        position.0 -= x;
        position.1 -= y;
    }
    positions.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    positions
}

#[derive(Clone, Copy)]
enum PdfConsumer {
    Prose,
    Table,
    Header,
    Footer,
}

fn assert_pdf_consumer_geometry(consumer: PdfConsumer) {
    for &(bytes, oracle) in FACES {
        for case in references(oracle) {
            let mut options = pdf_options(bytes);
            let (source, size) = match consumer {
                PdfConsumer::Prose => (case.source.to_owned(), SIZE),
                PdfConsumer::Table => {
                    options.table_font_size = Some(SIZE);
                    (format!("| |\n|---|\n| {} |\n", case.source), SIZE)
                }
                PdfConsumer::Header | PdfConsumer::Footer => {
                    // Running text has the documented 9 pt size at the 11 pt
                    // body default. An empty body isolates its painted glyphs.
                    options.base_font_size = Some(11.0);
                    let band = match consumer {
                        PdfConsumer::Header => &mut options.running.header,
                        _ => &mut options.running.footer,
                    };
                    band.left = Some(case.source.to_owned());
                    (String::new(), 9.0)
                }
            };
            let pdf = render_pdf(&source, &options).unwrap();
            let streams = pdf_content::page_content_streams(&pdf);
            assert_eq!(streams.len(), 1);
            let stream = &streams[0];
            assert_eq!(
                stream.matches(&actual_text(case.source)).count(),
                1,
                "{}",
                case.name
            );
            let mut matrix = [0.0; 6];
            let mut painted = Vec::new();
            for operation in pdf_content::operations(stream) {
                match operation.operator {
                    "Tm" => {
                        matrix = std::array::from_fn(|i| operation.operands[i].parse().unwrap())
                    }
                    "Tj" => {
                        let ids = pdf_content::glyph_ids(&operation);
                        assert_eq!(ids.len(), 1, "positioned glyphs use individual matrices");
                        assert_ne!(ids[0], 0, "production Arabic must not paint .notdef");
                        painted.push((matrix[4], matrix[5]));
                    }
                    "TJ" => panic!("production Arabic must use positioned glyph painting"),
                    _ => {}
                }
            }
            let mut pen = 0.0;
            let expected = case
                .glyphs
                .iter()
                .map(|glyph| {
                    let position = (
                        (pen + glyph[5] as f32) * size / 1000.0,
                        glyph[6] as f32 * size / 1000.0,
                    );
                    pen += glyph[3] as f32;
                    position
                })
                .collect::<Vec<_>>();
            assert_eq!(painted.len(), expected.len(), "{}", case.name);
            for (painted, expected) in normalized(painted).into_iter().zip(normalized(expected)) {
                near(painted.0, expected.0, case.name);
                near(painted.1, expected.1, case.name);
            }
            let layer = verification_text_layer(&parse_markdown(&source), &options).unwrap();
            let running = matches!(consumer, PdfConsumer::Header | PdfConsumer::Footer);
            // Running slots are pagination artifacts. Their logical source
            // lives in the PDF ActualText checked above, and must not leak
            // into the verification API's body reading text.
            assert_eq!(
                layer.pages[0]
                    .runs
                    .iter()
                    .filter(|run| run.text == case.source)
                    .count(),
                usize::from(!running),
                "{}",
                case.name
            );
            if running {
                assert!(layer.pages[0].runs.iter().all(|run| run.text.is_empty()));
                let kind = match consumer {
                    PdfConsumer::Header => "Header",
                    _ => "Footer",
                };
                assert!(stream.contains(&format!(
                    "/Artifact <</Type /Pagination /Subtype /{kind}>> BDC"
                )));
            }
            assert!(
                layer.pages[0]
                    .runs
                    .iter()
                    .all(|run| run.overshoot.is_none())
            );
        }
    }
}

#[test]
fn production_arabic_pdf_paints_independent_mark_positions_and_original_actual_text() {
    assert_pdf_consumer_geometry(PdfConsumer::Prose);
}

#[test]
fn production_arabic_table_cells_paint_independent_glyph_positions_and_logical_text() {
    assert_pdf_consumer_geometry(PdfConsumer::Table);
}

#[test]
fn production_arabic_running_headers_paint_independent_glyph_positions_and_logical_text() {
    assert_pdf_consumer_geometry(PdfConsumer::Header);
}

#[test]
fn production_arabic_running_footers_paint_independent_glyph_positions_and_logical_text() {
    assert_pdf_consumer_geometry(PdfConsumer::Footer);
}

/// Select the complete TOC row's ActualText scope. Body headings use the same
/// source at a different size; leaders and page labels use ordinary TJ shows.
fn toc_title_positions(stream: &str, logical_row: &str) -> Vec<(f32, f32)> {
    let actual = actual_text(logical_row);
    let encoded = actual.strip_prefix("/ActualText ").unwrap();
    let mut scopes = Vec::new();
    let mut matching_scopes = 0;
    let mut labels = 0;
    let mut matrix = [0.0; 6];
    let mut painted = Vec::new();
    for operation in pdf_content::operations(stream) {
        match operation.operator {
            "BDC" | "BMC" => {
                let matching = operation
                    .operands
                    .windows(2)
                    .any(|pair| pair == ["/ActualText", encoded]);
                matching_scopes += usize::from(matching);
                scopes.push(matching || scopes.last().copied().unwrap_or(false));
            }
            "EMC" => {
                scopes.pop().expect("balanced marked content");
            }
            "Tm" => matrix = std::array::from_fn(|i| operation.operands[i].parse().unwrap()),
            "Tj" if scopes.last() == Some(&true) => {
                let ids = pdf_content::glyph_ids(&operation);
                assert_eq!(
                    ids.len(),
                    1,
                    "retained title glyphs have individual matrices"
                );
                assert_ne!(ids[0], 0, "production Arabic must not paint .notdef");
                painted.push((matrix[4], matrix[5]));
            }
            "TJ" if scopes.last() == Some(&true) => labels += 1,
            _ => {}
        }
    }
    assert!(scopes.is_empty());
    assert_eq!(matching_scopes, 1, "one logical TOC row");
    assert!(labels >= 1, "the TOC row includes its page label");
    painted
}

#[test]
fn production_arabic_toc_titles_paint_independent_glyph_positions_and_logical_text() {
    for &(bytes, oracle) in FACES {
        for case in references(oracle) {
            let options = pdf_options(bytes);
            let source = format!("# {}\n\n[[TOC]]\n", case.source);
            let pdf = render_pdf(&source, &options).unwrap();
            let streams = pdf_content::page_content_streams(&pdf);
            assert_eq!(streams.len(), 1);
            let layer = verification_text_layer(&parse_markdown(&source), &options).unwrap();
            let rows = layer.pages[0]
                .runs
                .iter()
                .filter(|run| run.kind == "paragraph" && run.text.starts_with(case.source))
                .collect::<Vec<_>>();
            assert_eq!(rows.len(), 1, "{}", case.name);
            near(rows[0].size, SIZE, case.name);
            let suffix = rows[0].text.strip_prefix(case.source).unwrap();
            assert_eq!(suffix.replace([' ', '.'], ""), "1");
            assert!(
                suffix.starts_with(' '),
                "the page label is separated from its title"
            );
            let painted = toc_title_positions(&streams[0], &rows[0].text);
            let mut pen = 0.0;
            let expected = case
                .glyphs
                .iter()
                .map(|glyph| {
                    let position = (
                        (pen + glyph[5] as f32) * SIZE / 1000.0,
                        glyph[6] as f32 * SIZE / 1000.0,
                    );
                    pen += glyph[3] as f32;
                    position
                })
                .collect::<Vec<_>>();
            assert_eq!(painted.len(), expected.len(), "{}", case.name);
            for (painted, expected) in normalized(painted).into_iter().zip(normalized(expected)) {
                near(painted.0, expected.0, case.name);
                near(painted.1, expected.1, case.name);
            }
            assert!(
                layer.pages[0]
                    .runs
                    .iter()
                    .all(|run| run.overshoot.is_none())
            );
        }
    }
}

#[test]
fn production_arabic_editor_keeps_joined_marks_through_edits_and_wrapping() {
    for &(bytes, oracle) in FACES {
        let font = Font::parse_static(bytes).unwrap();
        let id = FontId::from_font_data(bytes);
        let mut session = BidirectionalFlowSession::new_with_source_options(
            "سلام بَب",
            1,
            FlowDisplayLimits::default(),
            options(120.0),
            Some(Profile::CommonMarkGfm),
            false,
            Direction::RightToLeft,
            shaper(&font, id),
        )
        .unwrap();
        let at = session.source().find("بَب").unwrap();
        session
            .edit(
                session.revision(),
                SourceSpan::new(at, at + "بَب".len()),
                "بلَاِ",
                FlowAssetReuse::Invalidate,
                shaper(&font, id),
            )
            .unwrap();
        assert_eq!(session.source(), "سلام بلَاِ");
        session.reflow(options(26.0), shaper(&font, id)).unwrap();
        let parts = texts(session.display().items());
        assert!(parts.windows(2).any(|p| p[0].bounds.y != p[1].bounds.y));
        let expected = references(oracle)
            .into_iter()
            .find(|case| case.name == "joined_ligature_both_components")
            .unwrap()
            .glyphs
            .into_iter()
            .map(|glyph| glyph[0] as u16)
            .collect::<Vec<_>>();
        let glyphs = parts
            .iter()
            .flat_map(|p| &p.font_run.as_ref().unwrap().glyphs)
            .map(|glyph| glyph.glyph_id)
            .collect::<Vec<_>>();
        assert!(glyphs.windows(expected.len()).any(|ids| ids == expected));
        assert_eq!(session.display().reading_order()[0].text, "سلام بلَاِ");
        let before = session.display().clone();
        let revision = session.revision();
        let layout = session.layout_revision();
        assert!(
            session
                .replace_source(revision, "א", FlowAssetReuse::Invalidate, shaper(&font, id),)
                .is_err()
        );
        assert_eq!(session.source(), "سلام بلَاِ");
        assert_eq!(session.display(), &before);
        assert_eq!(
            (session.revision(), session.layout_revision()),
            (revision, layout)
        );
    }
}
