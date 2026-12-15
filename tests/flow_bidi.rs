//! Actual Flow reflow against the independent saved FriBidi/HarfBuzz fixture.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::display::{AccessibleReadingRole, DisplayItem, DisplayList, DisplayTextRun};
use franken_markdown::flow_display::{
    FlowInlineStyle, FlowLayoutError, FlowLayoutOptions, FlowShapingContext, FlowTextRole,
    ResumableFlowDisplay,
};
use franken_markdown::text::shaping::{ShapeBudget, ShapeOptions};
use franken_markdown::text::text_run::bidi::LineError;
use franken_markdown::text::{
    CaretAffinity, Direction, Font, FontId, FontOrigin, OwnedTextRun, TextRunContext,
    TextRunMetrics,
};
use std::ops::Range;

const FACE: &[u8] = include_bytes!("../fmd-font/fonts/test-bidi/FmdBidi.ttf");

fn options(width: f32) -> FlowLayoutOptions {
    FlowLayoutOptions {
        viewport_width: width,
        body_size: 10.0,
        code_size: 10.0,
        ..FlowLayoutOptions::default()
    }
}

fn engine(source: &str, batch: usize) -> ResumableFlowDisplay {
    let mut engine = ResumableFlowDisplay::new(source, batch);
    engine.process_all().unwrap();
    engine
}

fn font_shape(
    font: &Font,
    budget: &mut ShapeBudget,
    text: &str,
    size: f32,
    _role: FlowTextRole,
    style: FlowInlineStyle,
    context: FlowShapingContext,
) -> Result<OwnedTextRun, String> {
    let shaped = font
        .shape_budgeted(
            text,
            &ShapeOptions {
                direction: context.direction,
                script: context.script,
                ..ShapeOptions::default()
            },
            budget,
        )
        .map_err(|error| error.to_string())?;
    let mut run = OwnedTextRun::from_shaped_run(
        TextRunContext {
            font_id: FontId(if style.bold { 2 } else { 1 }),
            font_size: size,
            direction: context.direction,
            script: context.script,
            language: *b"dflt",
            font_origin: FontOrigin::BundledFace,
        },
        &shaped,
        size / f32::from(font.units_per_em),
    )
    .map_err(|error| error.to_string())?;
    run.vertical_metrics = Some(TextRunMetrics {
        ascent: size * 0.8,
        descent: size * 0.2,
    });
    Ok(run)
}

fn render(
    engine: &ResumableFlowDisplay,
    base: Direction,
    options: FlowLayoutOptions,
) -> Result<DisplayList, FlowLayoutError> {
    let font = Font::parse_static(FACE).unwrap();
    let mut budget = ShapeBudget::new();
    engine.to_bidirectional_display_list(options, base, |text, size, role, style, context| {
        font_shape(&font, &mut budget, text, size, role, style, context)
    })
}

fn texts(list: &DisplayList) -> Vec<&DisplayTextRun> {
    list.items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Text(text) => Some(text),
            _ => None,
        })
        .collect()
}

/// Source offsets follow emitted logical fragments. Visual order comes only
/// from actual glyph cluster positions, independently of the bidi resolver.
fn visual_lines(list: &DisplayList) -> Vec<(Range<usize>, Vec<usize>)> {
    type VisualRow = (f32, Range<usize>, Vec<(f32, usize)>);
    let mut rows: Vec<VisualRow> = Vec::new();
    let mut byte = 0;
    for text in texts(list) {
        let run = text.font_run.as_ref().unwrap();
        if rows.last().is_none_or(|row| row.0 != text.bounds.y) {
            rows.push((text.bounds.y, byte..byte, Vec::new()));
        }
        let row = rows.last_mut().unwrap();
        for glyph in &run.glyphs {
            let cluster = &run.clusters[glyph.cluster_index];
            row.2.push((
                text.bounds.x + cluster.x_start,
                byte + cluster.byte_range.start,
            ));
        }
        byte += text.text.len();
        row.1.end = byte;
    }
    rows.into_iter()
        .map(|(_, range, mut positions)| {
            positions.sort_by(|a, b| a.0.total_cmp(&b.0));
            (range, positions.into_iter().map(|(_, byte)| byte).collect())
        })
        .collect()
}

#[test]
fn actual_flow_positions_match_all_78_saved_fribidi_cases() {
    let mut count = 0;
    for row in include_str!("../fmd-font/fonts/test-bidi/fribidi-reference.tsv")
        .lines()
        .filter(|row| !row.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let text = fields[1];
        let base = if fields[0] == "ltr" {
            Direction::LeftToRight
        } else {
            Direction::RightToLeft
        };
        // Code preserves leading/trailing spaces and bracket spellings. The
        // bidi path still uses actual font shaping, wrapping and hit geometry.
        let source = format!("```\n{text}\n```\n");
        let engine = engine(&source, 1);
        let list = render(&engine, base, options(500.0)).unwrap();
        assert_eq!(
            texts(&list)
                .iter()
                .map(|part| part.text.as_str())
                .collect::<String>(),
            text
        );
        let byte_offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).collect();
        let expected: Vec<_> = fields[3]
            .split(',')
            .map(|index| byte_offsets[index.parse::<usize>().unwrap()])
            .collect();
        let actual = visual_lines(&list);
        assert_eq!(actual.len(), 1, "{row}");
        assert_eq!(actual[0], (0..text.len(), expected), "{row}");
        assert_eq!(list.reading_order()[0].text, format!("{text}\n"));
        for part in texts(&list) {
            assert!(part.source_span.slice(&source).is_some());
            assert!(part.bounds.x >= -0.001 && part.bounds.right() <= 500.001);
        }
        count += 1;
    }
    assert_eq!(count, 78);
}

#[test]
fn wrapping_retains_independent_paragraph_number_bracket_and_whitespace_context() {
    let references: Vec<Vec<&str>> =
        include_str!("../fmd-font/fonts/test-bidi/paragraph-reference.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split('\t').collect())
            .collect();
    for text in ["a ب 12,34 b", "a (ب 12) ب", "ب (a 12) a", "ب a   b ب"] {
        for base in [Direction::LeftToRight, Direction::RightToLeft] {
            let source = format!("```\n{text}\n```\n");
            let list = render(&engine(&source, 2), base, options(26.0)).unwrap();
            let lines = visual_lines(&list);
            assert_eq!(lines.len(), 2, "{text:?} {base:?}");
            let mut byte_offsets: Vec<_> = text.char_indices().map(|(byte, _)| byte).collect();
            byte_offsets.push(text.len());
            for (range, actual) in lines {
                let start = byte_offsets.binary_search(&range.start).unwrap();
                let end = byte_offsets.binary_search(&range.end).unwrap();
                let direction = if base == Direction::LeftToRight {
                    "ltr"
                } else {
                    "rtl"
                };
                let reference = references
                    .iter()
                    .find(|fields| {
                        fields[0] == direction
                            && fields[1] == text
                            && fields[2].parse::<usize>().unwrap() == start
                            && fields[3].parse::<usize>().unwrap() == end
                    })
                    .unwrap();
                let expected: Vec<_> = reference[6]
                    .split(',')
                    .map(|index| byte_offsets[index.parse::<usize>().unwrap()])
                    .collect();
                assert_eq!(actual, expected, "{text:?} {base:?} {range:?}");
            }
            for part in texts(&list) {
                assert!(part.bounds.right() <= 26.001);
            }
        }
    }
}

#[test]
fn wrapped_ascii_digits_and_separators_retain_the_preceding_arabic_number_script() {
    let source = "١2,34";
    let list = render(&engine(source, 1), Direction::RightToLeft, options(4.0)).unwrap();
    assert!(visual_lines(&list).len() > 1);
    assert_eq!(
        texts(&list)
            .iter()
            .map(|part| part.text.as_str())
            .collect::<String>(),
        source
    );
    for part in texts(&list) {
        let run = part.font_run.as_ref().unwrap();
        assert_eq!(run.context.script, *b"arab", "{}", run.logical_text);
        assert_eq!(run.context.direction, Direction::LeftToRight);
    }
}

#[test]
fn styled_links_and_strikes_follow_visual_fragments_without_reordering_reading_text() {
    let source = "[**a**](https://example.test/a)~~[ب(aa)]ب~~";
    let list = render(&engine(source, 1), Direction::RightToLeft, options(180.0)).unwrap();
    let logical = "a[ب(aa)]ب";
    assert_eq!(list.reading_order()[0].text, logical);
    assert_eq!(
        texts(&list)
            .iter()
            .map(|part| part.text.as_str())
            .collect::<String>(),
        logical
    );
    let offsets: Vec<_> = logical.char_indices().map(|(byte, _)| byte).collect();
    let expected = [8, 7, 6, 4, 5, 3, 2, 1, 0].map(|index| offsets[index]);
    assert_eq!(visual_lines(&list)[0].1, expected);
    let linked = texts(&list)
        .into_iter()
        .find(|part| part.text == "a")
        .unwrap();
    assert_eq!(linked.font_run.as_ref().unwrap().context.font_id, FontId(2));
    assert_eq!(linked.color_role, "link");
    assert_eq!(
        list.link_at_point(
            linked.bounds.x + linked.bounds.width * 0.5,
            linked.bounds.y + 1.0
        )
        .unwrap()
        .anchor_id,
        "https://example.test/a"
    );
    let strikes: Vec<_> = list
        .items()
        .iter()
        .filter_map(|item| match item {
            DisplayItem::Vector(vector) if vector.color_role == "strikethrough" => Some(vector),
            _ => None,
        })
        .collect();
    assert!(!strikes.is_empty());
    for strike in strikes {
        assert!(
            texts(&list)
                .iter()
                .any(|part| part.bounds.x == strike.bounds.x
                    && part.bounds.width == strike.bounds.width
                    && part.color_role != "link")
        );
    }
}

#[test]
fn combining_marks_ligatures_and_mirrors_keep_original_caret_and_selection_ranges() {
    let source = "a(بَب ١٢.٣)fi";
    let list = render(&engine(source, 1), Direction::RightToLeft, options(120.0)).unwrap();
    assert_eq!(
        texts(&list)
            .iter()
            .map(|part| part.text.as_str())
            .collect::<String>(),
        source
    );
    let mut has_attached_mark = false;
    let mut has_ligature = false;
    for text in texts(&list) {
        let run = text.font_run.as_ref().unwrap();
        assert_eq!(run.logical_text, text.text);
        for cluster in &run.clusters {
            let piece = &run.logical_text[cluster.byte_range.clone()];
            has_attached_mark |= piece == "بَ";
            has_ligature |= piece == "fi";
            let caret = run
                .hit_test(cluster.x_start + cluster.advance() * 0.25)
                .caret;
            assert_eq!(
                run.caret_at_byte(caret.byte_offset, caret.affinity),
                Some(caret)
            );
            assert_eq!(
                run.caret_at_utf16(caret.utf16_offset, caret.affinity),
                Some(caret)
            );
            assert!(
                run.caret_at_byte(cluster.byte_range.start, CaretAffinity::Leading)
                    .is_some()
            );
            let selection =
                run.selection_rects(cluster.byte_range.clone(), 0.0, text.bounds.height);
            assert!(!selection.is_empty());
        }
    }
    assert!(has_attached_mark && has_ligature);
}

#[test]
fn placed_mirrored_brackets_marks_and_arabic_numbers_match_harfbuzz_positions() {
    let references: Vec<Vec<&str>> =
        include_str!("../fmd-font/fonts/test-bidi/harfbuzz-reference.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split('\t').collect())
            .collect();
    for source in ["(بَب)", "[ب]", "{ب}", "١٢.٣", "٠١٢٣٤٥٦٧٨٩"] {
        let list = render(
            &engine(&format!("**{source}**"), 1),
            Direction::RightToLeft,
            options(100.0),
        )
        .unwrap();
        let items = texts(&list);
        assert_eq!(items.len(), 1);
        let text = items[0];
        let run = text.font_run.as_ref().unwrap();
        let reference = references
            .iter()
            .find(|fields| fields[2] == source)
            .unwrap();
        let records: Vec<Vec<i32>> = reference[3]
            .split(';')
            .map(|record| {
                record
                    .split(',')
                    .map(|field| field.parse().unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(run.context.script, *b"arab");
        assert_eq!(
            run.context.direction,
            if reference[1] == "rtl" {
                Direction::RightToLeft
            } else {
                Direction::LeftToRight
            }
        );
        assert_eq!(run.glyphs.len(), records.len());
        for (glyph, record) in run.glyphs.iter().zip(records) {
            let cluster = &run.clusters[glyph.cluster_index];
            assert_eq!(i32::from(glyph.glyph_id), record[0]);
            assert_eq!(cluster.byte_range, record[1] as usize..record[2] as usize);
            for (actual, expected) in [
                glyph.x_advance,
                glyph.y_advance,
                glyph.x_offset,
                glyph.y_offset,
            ]
            .into_iter()
            .zip(&record[3..])
            {
                assert!((actual - *expected as f32 * 0.01).abs() < 0.00001);
            }
        }
        assert!((text.bounds.right() - 100.0).abs() < 0.0001);
        assert_eq!(text.text, source);
        assert_eq!(text.baseline_y, Some(13.0));
    }
}

#[test]
fn headings_lists_and_table_cells_share_directional_layout_and_semantic_owners() {
    let source =
        "# a(ب)b\n\n1. a ١٢ ب\n\n   > ب **a** ب\n\n| a | b |\n|:---|---:|\n| a(ب)b | ب a ب |";
    let list = render(&engine(source, 1), Direction::RightToLeft, options(180.0)).unwrap();
    assert!(list.anchors().any(|anchor| anchor.is_heading));
    let roles: Vec<_> = list.reading_order().iter().map(|node| &node.role).collect();
    assert!(roles.contains(&&AccessibleReadingRole::Heading { level: 1 }));
    assert!(roles.contains(&&AccessibleReadingRole::ListItem));
    assert!(roles.contains(&&AccessibleReadingRole::BlockQuote));
    let row = list
        .reading_order()
        .iter()
        .find(|node| node.role == AccessibleReadingRole::TableRow)
        .unwrap();
    assert_eq!(row.children[0].text, "a(ب)b");
    assert_eq!(row.children[1].text, "ب a ب");
    for cell in &row.children {
        for part in texts(&list).iter().filter(|part| {
            part.bounds.y >= cell.bounds.y
                && part.bounds.bottom() <= cell.bounds.bottom()
                && part.bounds.x >= cell.bounds.x
                && part.bounds.x < cell.bounds.right()
        }) {
            assert!(part.bounds.right() <= cell.bounds.right() + 0.001);
        }
    }
    assert_eq!(
        list,
        render(&engine(source, 100), Direction::RightToLeft, options(180.0)).unwrap()
    );
}

#[test]
fn rtl_financial_tables_align_original_decimals_through_mirrored_parentheses_and_styles() {
    let source =
        "| a | b |\n|---|---.|\n| a | 12.3 |\n| b | (123.45) |\n| ab | **34**.5 |\n| ba | (42%) |";
    let list = render(&engine(source, 1), Direction::RightToLeft, options(180.0)).unwrap();
    let mut anchors = Vec::new();
    for part in texts(&list) {
        if let Some(at) = part.text.find('.') {
            let run = part.font_run.as_ref().unwrap();
            let cluster = run
                .clusters
                .iter()
                .find(|cluster| cluster.byte_range.start == at)
                .unwrap();
            anchors.push(part.bounds.x + cluster.x_start);
        }
    }
    assert_eq!(anchors.len(), 3);
    let integer = texts(&list)
        .into_iter()
        .find(|part| part.text.contains("42"))
        .unwrap();
    let run = integer.font_run.as_ref().unwrap();
    let at = integer.text.find("42").unwrap() + 2;
    let cluster = run
        .clusters
        .iter()
        .find(|cluster| cluster.byte_range.end == at)
        .unwrap();
    assert_eq!(run.context.direction, Direction::LeftToRight);
    anchors.push(integer.bounds.x + cluster.x_end);
    assert!(anchors.iter().all(|x| (x - anchors[0]).abs() < 0.0001));
    let rows: Vec<_> = list
        .reading_order()
        .iter()
        .filter(|node| node.role == AccessibleReadingRole::TableRow)
        .collect();
    assert_eq!(rows[1].children[1].text, "(123.45)");
    assert_eq!(rows[2].children[1].text, "34.5");
}

#[test]
fn bounded_windows_preserve_a_long_paragraph_without_inventing_line_breaks() {
    let source = format!("{}a", "a ب 12 b ".repeat(300));
    let engine = engine(&source, 7);
    let wide = render(&engine, Direction::LeftToRight, options(90.0)).unwrap();
    let small = render(
        &engine,
        Direction::LeftToRight,
        FlowLayoutOptions {
            max_shape_bytes: 96,
            ..options(90.0)
        },
    )
    .unwrap();
    assert_eq!(small, wide);
    assert_eq!(
        texts(&small)
            .iter()
            .map(|part| part.text.as_str())
            .collect::<String>(),
        source
    );
}

#[test]
fn unsupported_profiles_wrong_host_context_and_exhausted_budgets_publish_nothing() {
    for source in ["a\u{202e}b", "a\u{2067}ب", "aאb", "a\tb", "a中b"] {
        let source = format!("```\n{source}\n```\n");
        assert!(matches!(
            render(&engine(&source, 1), Direction::LeftToRight, options(100.0)),
            Err(FlowLayoutError::Bidirectional(
                LineError::Unsupported { .. }
            ))
        ));
    }
    for source in ["ب**ب**", "ب[ب](#a)", "a $x$ ب", "a ![a](badge.png) ب"] {
        assert!(
            matches!(
                render(&engine(source, 1), Direction::LeftToRight, options(100.0)),
                Err(FlowLayoutError::UnsupportedBidirectional(_))
            ),
            "{source}"
        );
    }
    let engine = engine("a(ب)b", 1);
    let font = Font::parse_static(FACE).unwrap();
    let result = engine.to_bidirectional_display_list(
        options(100.0),
        Direction::RightToLeft,
        |text, size, role, style, context| {
            let mut run = font_shape(
                &font,
                &mut ShapeBudget::new(),
                text,
                size,
                role,
                style,
                context,
            )?;
            run.context.direction = Direction::LeftToRight;
            Ok(run)
        },
    );
    assert!(matches!(result, Err(FlowLayoutError::Shaping(_))));
    for limits in [
        FlowLayoutOptions {
            max_total_shape_bytes: 8,
            ..options(100.0)
        },
        FlowLayoutOptions {
            max_lines: 0,
            ..options(100.0)
        },
        FlowLayoutOptions {
            max_items: 1,
            ..options(100.0)
        },
    ] {
        assert!(matches!(
            render(&engine, Direction::RightToLeft, limits),
            Err(FlowLayoutError::BudgetExceeded(_))
        ));
    }
    assert!(render(&engine, Direction::RightToLeft, options(100.0)).is_ok());
}

#[test]
fn original_shaper_apis_retain_their_latin_geometry() {
    let source = "# a **b**\n\na [b](https://example.test) fi\n\n| a | b |\n|---|---|\n| ab | ba |";
    let engine = engine(source, 1);
    let font = Font::parse_static(FACE).unwrap();
    let mut budget = ShapeBudget::new();
    let old = engine
        .to_styled_display_list(options(100.0), |text, size, role, style| {
            font_shape(
                &font,
                &mut budget,
                text,
                size,
                role,
                style,
                FlowShapingContext {
                    direction: Direction::LeftToRight,
                    script: *b"latn",
                },
            )
        })
        .unwrap();
    let new = render(&engine, Direction::LeftToRight, options(100.0)).unwrap();
    assert_eq!(new, old);
}

#[test]
fn empty_lines_headings_items_and_cells_do_not_require_an_rtl_latin_shape() {
    for source in [
        "",
        "#\n\n```\n\n\n```",
        "1.\n\n2. a\n",
        "| a | b |\n|---|---|\n| | |\n| a | ب |",
    ] {
        let list = render(&engine(source, 1), Direction::RightToLeft, options(120.0)).unwrap();
        for part in texts(&list) {
            let run = part.font_run.as_ref().unwrap();
            if run.context.script == *b"latn" {
                assert_eq!(run.context.direction, Direction::LeftToRight);
            }
        }
    }
}
