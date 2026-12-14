//! Directional contents retain independent glyph geometry, logical titles and
//! real page destinations while preserving the physical page-number column.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::book::{BookInput, BookRenderer};
use franken_markdown::pdf::verification_text_layer_result;
use franken_markdown::{
    Block, FontAssets, Inline, PdfASettings, PdfEmitOptions, PdfOptions, parse_markdown,
    render_pdf, render_pdf_document, render_pdf_document_emitted,
};
use std::collections::{BTreeMap, BTreeSet};

const FONT: &[u8] = include_bytes!("../fmd-font/fonts/test-bidi/FmdBidi.ttf");
const SIZE: f32 = 10.0;

fn options() -> PdfOptions {
    PdfOptions {
        font_assets: FontAssets {
            body_regular: Some(FONT.to_vec()),
            body_bold: Some(FONT.to_vec()),
            body_italic: Some(FONT.to_vec()),
            body_bold_italic: Some(FONT.to_vec()),
            ..FontAssets::default()
        },
        base_font_size: Some(SIZE),
        ragged_right: true,
        ..PdfOptions::default()
    }
}

fn narrow_options(width: f32) -> PdfOptions {
    let mut opts = options();
    opts.theme.page.size.width_pt = width + 48.0;
    opts.theme.page.size.height_pt = 400.0;
    opts.theme.page.margins = franken_markdown::theme::PageMargins {
        top_pt: 24.0,
        right_pt: 24.0,
        bottom_pt: 24.0,
        left_pt: 24.0,
    };
    opts
}

fn string(value: &str) -> String {
    if let Some(hex) = value
        .strip_prefix("<FEFF")
        .and_then(|value| value.strip_suffix('>'))
    {
        let (units, remainder) = hex.as_bytes().as_chunks::<4>();
        assert!(remainder.is_empty());
        let units: Vec<_> = units
            .iter()
            .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
            .collect();
        return String::from_utf16(&units).unwrap();
    }
    let value = value.strip_prefix('(').unwrap().strip_suffix(')').unwrap();
    let mut chars = value.chars();
    let mut text = String::new();
    while let Some(ch) = chars.next() {
        text.push(if ch == '\\' {
            chars.next().unwrap()
        } else {
            ch
        });
    }
    text
}

#[derive(Debug)]
struct Paint {
    ids: Vec<u16>,
    font: String,
    size: f32,
    x: f32,
    y: f32,
    positioned: bool,
}

struct Scope {
    text: String,
    paints: Vec<usize>,
}

struct Content {
    paints: Vec<Paint>,
    scopes: Vec<Scope>,
}

fn content(stream: &str) -> Content {
    let mut result = Content {
        paints: Vec::new(),
        scopes: Vec::new(),
    };
    let mut stack = Vec::new();
    let mut matrix = [0.0; 6];
    let mut font = String::new();
    let mut size = 0.0;
    for operation in pdf_content::operations(stream) {
        match operation.operator {
            "BDC" | "BMC" => {
                let scope = operation
                    .operands
                    .iter()
                    .position(|value| *value == "/ActualText")
                    .map(|index| {
                        let next = result.scopes.len();
                        result.scopes.push(Scope {
                            text: string(operation.operands[index + 1]),
                            paints: Vec::new(),
                        });
                        next
                    });
                stack.push(scope);
            }
            "EMC" => {
                stack.pop().expect("balanced marked content");
            }
            "Tf" => {
                font = operation.operands[0].to_owned();
                size = operation.operands[1].parse().unwrap();
            }
            "Tm" => {
                matrix = std::array::from_fn(|index| operation.operands[index].parse().unwrap());
            }
            "Tj" | "TJ" => {
                for &scope in stack.iter().flatten() {
                    result.scopes[scope].paints.push(result.paints.len());
                }
                result.paints.push(Paint {
                    ids: pdf_content::glyph_ids(&operation),
                    font: font.clone(),
                    size,
                    x: matrix[4],
                    y: matrix[5],
                    positioned: operation.operator == "Tj",
                });
            }
            _ => {}
        }
    }
    assert!(stack.is_empty());
    result
}

fn source_width(text: &str) -> f32 {
    let font = franken_markdown::text::Font::parse_static(FONT).unwrap();
    let glyphs: Vec<_> = text.chars().map(|ch| font.glyph_index(ch)).collect();
    let advances: i32 = glyphs
        .iter()
        .map(|&gid| i32::from(font.advance_width(gid)))
        .sum();
    let kern = font.gpos_kerning();
    let kerning: i32 = glyphs
        .windows(2)
        .map(|pair| i32::from(kern.pair(pair[0], pair[1])))
        .sum();
    (advances + kerning) as f32 * SIZE / f32::from(font.units_per_em)
}

#[test]
fn toc_titles_match_independent_harfbuzz_geometry_before_leaders_and_labels() {
    let font = franken_markdown::text::Font::parse_static(FONT).unwrap();
    let opts = options();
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
            .map(|record| {
                record
                    .split(',')
                    .map(|value| value.parse().unwrap())
                    .collect()
            })
            .collect();
        // The body face uses the title, generated spaces/dots and page 1.
        // Retain source cmap glyphs and independently expected shaping GIDs.
        let mut keep: BTreeSet<u16> = source
            .chars()
            .chain(" .1".chars())
            .map(|ch| font.glyph_index(ch))
            .collect();
        keep.insert(0);
        keep.extend(records.iter().map(|record| record[0] as u16));
        let keep: Vec<_> = keep.into_iter().collect();
        let mut pen = 0.0;
        let mut expected = Vec::new();
        for record in records {
            expected.push((
                keep.binary_search(&(record[0] as u16)).unwrap() as u16,
                pen + record[5] as f32 / 100.0,
                record[6] as f32 / 100.0,
            ));
            pen += record[3] as f32 / 100.0;
        }
        let mut document = parse_markdown("[[TOC]]\n");
        document.blocks.push(Block::Heading {
            level: 1,
            inlines: vec![Inline::Text(source.into())],
        });
        let pdf = render_pdf_document(&document, &opts).unwrap();
        let streams = pdf_content::page_content_streams(&pdf);
        assert_eq!(streams.len(), 1);
        let content = content(&streams[0]);
        let toc = content
            .scopes
            .iter()
            .find(|scope| scope.text.starts_with(source) && scope.text != source)
            .expect("the TOC owns the complete logical title and page label");
        assert!(toc.text.ends_with(" 1"), "{}", toc.text);
        let title: Vec<_> = toc.paints[..expected.len()]
            .iter()
            .map(|&index| &content.paints[index])
            .collect();
        assert!(title.iter().all(|paint| {
            paint.positioned && paint.ids.len() == 1 && paint.ids[0] != 0 && paint.size == SIZE
        }));
        let x = title.iter().map(|paint| paint.x).reduce(f32::min).unwrap();
        let y = title.iter().map(|paint| paint.y).reduce(f32::min).unwrap();
        let mut actual: Vec<_> = title
            .iter()
            .map(|paint| (paint.ids[0], paint.x - x, paint.y - y))
            .collect();
        actual.sort_by_key(|paint| paint.0);
        expected.sort_by_key(|paint| paint.0);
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
        let generated: Vec<_> = toc.paints[title.len()..]
            .iter()
            .map(|&index| &content.paints[index])
            .collect();
        assert_eq!(generated.len(), 2, "one leader and one page label");
        assert!(generated.iter().all(|paint| !paint.positioned));
        assert!(
            generated[0].x >= x + pen,
            "leaders follow the complete visual title"
        );
        assert_eq!(
            generated[1].ids,
            [keep.binary_search(&font.glyph_index('1')).unwrap() as u16]
        );
        let right = opts.theme.page.size.width_pt - opts.theme.page.margins.right_pt;
        assert!((generated[1].x + source_width("1") - right).abs() < 0.015);
        let layer = verification_text_layer_result(&document, &opts).unwrap();
        assert!(layer.pages[0].runs.iter().any(|run| {
            run.kind == "paragraph" && run.text == toc.text && run.overshoot.is_none()
        }));
        checked += 1;
    }
    assert_eq!(checked, 7);
}

#[test]
fn wrapped_toc_titles_preserve_source_clusters_and_paragraph_direction() {
    for width in [40.0, 64.0, 90.0] {
        let opts = narrow_options(width);
        for title in ["بََ".repeat(18), "لا".repeat(24), "a بب ab لا fi ".repeat(8)] {
            let source = format!("[[TOC]]\n\n# {title}\n");
            let document = parse_markdown(&source);
            render_pdf_document(&document, &opts).unwrap();
            let layer = verification_text_layer_result(&document, &opts).unwrap();
            let rows: Vec<_> = layer
                .pages
                .iter()
                .flat_map(|page| &page.runs)
                .filter(|run| run.kind == "paragraph" && !run.text.is_empty())
                .collect();
            assert!(rows.len() > 1, "{width}: {title}");
            assert!(
                rows.iter()
                    .all(|row| row.size == SIZE && row.overshoot.is_none())
            );
            let heading_page = layer
                .pages
                .iter()
                .find(|page| page.runs.iter().any(|run| run.kind == "heading"))
                .unwrap()
                .number;
            let mut retained: Vec<_> = rows.iter().map(|row| row.text.as_str()).collect();
            let last = retained.last_mut().unwrap();
            *last = last
                .strip_suffix(&heading_page.to_string())
                .unwrap()
                .trim_end_matches([' ', '.']);
            assert!(retained.iter().all(|row| !row.starts_with('\u{064e}')));
            assert!(
                retained
                    .windows(2)
                    .all(|pair| { !(pair[0].ends_with('ل') && pair[1].starts_with('ا')) }),
                "lam-alef must remain one retained cluster"
            );
            let compact = |value: &str| {
                value
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>()
            };
            assert_eq!(compact(&retained.concat()), compact(&title));
        }
    }

    // Heading hard breaks become spaces in the collected TOC label. The
    // continuation's digits still belong to its original RTL paragraph.
    let opts = narrow_options(40.0);
    let mut document = parse_markdown("[[TOC]]\n");
    document.blocks.push(Block::Heading {
        level: 2,
        inlines: vec![
            Inline::Text("بببب".into()),
            Inline::HardBreak,
            Inline::Text("12 ab".into()),
        ],
    });
    let pdf = render_pdf_document(&document, &opts).unwrap();
    let stream = pdf_content::page_content_streams(&pdf).join("\n");
    let content = content(&stream);
    let continuation = content
        .scopes
        .iter()
        .find(|scope| {
            scope.text.starts_with("12 ab") && content.paints[scope.paints[0]].size == SIZE
        })
        .expect("the second TOC line retains the full Latin-and-number substring");
    let paints: Vec<_> = continuation
        .paints
        .iter()
        .map(|&index| &content.paints[index])
        .collect();
    assert!(paints.len() >= 5);
    assert!(
        paints[0].x > paints[3].x,
        "digits must follow the Latin word visually"
    );
}

#[test]
fn narrow_toc_separates_logical_page_labels_and_can_use_a_label_only_row() {
    let opts = narrow_options(40.0);
    let title = "بببببب";
    let source = format!("[[TOC]]\n\n# {title}\n");
    let document = parse_markdown(&source);
    let pdf = render_pdf_document(&document, &opts).unwrap();
    let layer = verification_text_layer_result(&document, &opts).unwrap();
    let toc = layer
        .pages
        .iter()
        .flat_map(|page| &page.runs)
        .find(|run| run.kind == "paragraph" && run.text.starts_with(title))
        .unwrap();
    assert_eq!(
        toc.text,
        format!("{title} 1"),
        "no leaders must still leave a logical separator"
    );
    let stream = pdf_content::page_content_streams(&pdf).join("\n");
    assert!(
        content(&stream)
            .scopes
            .iter()
            .any(|scope| scope.text == toc.text)
    );

    // A long ordinal leaves one body em beside its hanging marker. The
    // reserved page-number column is too narrow for the saved lam-alef
    // cluster (HarfBuzz GID 19, 500 font units), but the full measure admits it.
    let reserved = source_width("1") + 2.0 * source_width(" ");
    let full = (5.0 + reserved - 1.0).max(SIZE);
    assert!(full - reserved < 4.5);
    let opts = narrow_options(source_width("123456.") + SIZE + full);
    let document = parse_markdown("123456. [[TOC]]\n\n# لا\n");
    let pdf = render_pdf_document(&document, &opts).unwrap();
    let layer = verification_text_layer_result(&document, &opts).unwrap();
    let rows: Vec<_> = layer
        .pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|run| run.kind == "paragraph" && !run.text.is_empty())
        .collect();
    assert_eq!(rows.len(), 2);
    // The existing hanging-list contract puts its complete ordinal on the
    // first TOC baseline. The page label still gets its own second baseline.
    assert_eq!(rows[0].text.strip_prefix("123456.").unwrap(), "لا");
    assert_eq!(rows[1].text, "1");
    assert!(
        rows.iter()
            .all(|row| row.overshoot.is_none() && row.size == SIZE)
    );
    let stream = pdf_content::page_content_streams(&pdf).join("\n");
    let content = content(&stream);
    assert!(
        content
            .scopes
            .iter()
            .any(|scope| scope.text == rows[0].text)
    );
    assert_eq!(
        content
            .scopes
            .iter()
            .filter(|scope| scope.text == "لا")
            .count(),
        1
    );
}

// Object boundaries come from the actual xref, never delimiter-like bytes
// inside an embedded font. The array index is the object number minus one.
fn objects(pdf: &[u8]) -> Vec<&[u8]> {
    let at = pdf
        .windows(9)
        .rposition(|part| part == b"startxref")
        .unwrap();
    let offset: usize = std::str::from_utf8(&pdf[at + 9..])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut lines = std::str::from_utf8(&pdf[offset..]).unwrap().lines();
    assert_eq!(lines.next(), Some("xref"));
    let header: Vec<_> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(header[0], "0");
    let count: usize = header[1].parse().unwrap();
    assert_eq!(lines.next().unwrap().trim(), "0000000000 65535 f");
    let mut positions = Vec::new();
    for id in 1..count {
        let row: Vec<_> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(&row[1..], ["00000", "n"]);
        let position: usize = row[0].parse().unwrap();
        assert!(position < offset);
        assert!(pdf[position..].starts_with(format!("{id} 0 obj").as_bytes()));
        positions.push((position, id));
    }
    positions.sort_unstable();
    let mut result = vec![&pdf[..0]; count - 1];
    for (index, &(start, id)) in positions.iter().enumerate() {
        let end = positions.get(index + 1).map_or(offset, |&(next, _)| next);
        result[id - 1] = &pdf[start..end];
    }
    result
}

fn dictionary(object: &[u8]) -> &str {
    let end = object
        .windows(8)
        .position(|part| part == b"\nstream\n")
        .unwrap_or(object.len());
    std::str::from_utf8(&object[..end]).unwrap()
}

fn integer(dictionary: &str, key: &str) -> usize {
    dictionary
        .split_once(key)
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn array<'a>(dictionary: &'a str, key: &str) -> Vec<&'a str> {
    dictionary
        .split_once(key)
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .collect()
}

fn references(dictionary: &str, key: &str) -> Vec<usize> {
    let fields = array(dictionary, key);
    let (references, remainder) = fields.as_chunks::<3>();
    assert!(remainder.is_empty());
    references
        .iter()
        .map(|fields| {
            assert_eq!(&fields[1..], ["0", "R"]);
            fields[0].parse().unwrap()
        })
        .collect()
}

fn object_stream(object: &[u8]) -> String {
    let at = object
        .windows(8)
        .position(|part| part == b"\nstream\n")
        .unwrap();
    let dictionary = dictionary(object);
    let length = integer(dictionary, "/Length ");
    let payload = &object[at + 8..at + 8 + length];
    let bytes = if dictionary.contains("/FlateDecode") {
        franken_markdown::zlib_decompress(payload, 1 << 24).unwrap()
    } else {
        payload.to_vec()
    };
    String::from_utf8(bytes).unwrap()
}

fn unicode_map(objects: &[&[u8]], font: usize) -> BTreeMap<u16, String> {
    let cmap = object_stream(objects[integer(dictionary(objects[font - 1]), "/ToUnicode ") - 1]);
    let mut active = false;
    let mut map = BTreeMap::new();
    for line in cmap.lines() {
        if line.ends_with(" beginbfchar") {
            active = true;
            continue;
        }
        if line == "endbfchar" {
            active = false;
            continue;
        }
        if !active {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        let cid = u16::from_str_radix(fields[0].trim_matches(['<', '>']), 16).unwrap();
        let hex = fields[1].trim_matches(['<', '>']);
        let units: Vec<_> = hex
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
            .collect();
        map.insert(cid, String::from_utf16(&units).unwrap());
    }
    assert!(!map.is_empty());
    map
}

#[derive(Debug, PartialEq)]
struct Destination {
    page: usize,
    y: f32,
}

fn destination(dictionary: &str) -> Option<Destination> {
    dictionary.split_once("/Dest [")?;
    let fields = array(dictionary, "/Dest [");
    assert_eq!(&fields[1..5], ["0", "R", "/XYZ", "null"]);
    Some(Destination {
        page: fields[0].parse().unwrap(),
        y: fields[5].parse().unwrap(),
    })
}

fn annotation_at(objects: &[&[u8]], page: usize, paint: &Paint) -> usize {
    references(dictionary(objects[page - 1]), "/Annots [")
        .into_iter()
        .find(|&id| {
            let rect: Vec<f32> = array(dictionary(objects[id - 1]), "/Rect [")
                .iter()
                .map(|value| value.parse().unwrap())
                .collect();
            paint.x >= rect[0] - 0.02
                && paint.x <= rect[2] + 0.02
                && paint.y >= rect[1] - 0.02
                && paint.y <= rect[3] + 0.02
        })
        .expect("every TOC component has a physical link rectangle")
}

#[test]
fn book_contents_link_to_painted_chapters_across_page_digit_boundaries() {
    let inputs: Vec<_> = (1..=12)
        .map(|index| BookInput {
            path: format!("chapter-{index}.md"),
            source: format!("---\ntitle: بَب ab {index}\n---\n# بَب ab {index}\n\n## لا fi {index}\n"),
        })
        .collect();
    let renderer = BookRenderer::new(&inputs).unwrap();
    let mut opts = narrow_options(232.0);
    opts.theme.page.size.height_pt = 240.0;
    opts.toc = true;
    let pdf = renderer
        .render_pdf_with_options(&opts, PdfASettings::OFF)
        .unwrap();
    let report = renderer
        .verify_pdf_with_options(&opts, PdfASettings::OFF)
        .unwrap();
    let objects = objects(&pdf);
    let page_tree = objects
        .iter()
        .map(|object| dictionary(object))
        .find(|dict| dict.contains("/Type /Pages "))
        .unwrap();
    let pages = references(page_tree, "/Kids [");
    let streams = pdf_content::page_content_streams(&pdf);
    assert_eq!(pages.len(), report.layout.page_count);
    assert_eq!(pages.len(), streams.len());
    assert!(pages.len() >= 12);
    let outlines: Vec<_> = objects
        .iter()
        .map(|object| dictionary(object))
        .filter_map(|dict| {
            let destination = destination(dict)?;
            let tokens = pdf_content::tokens(dict);
            let title = tokens.iter().position(|token| *token == "/Title")?;
            Some((string(tokens[title + 1]), destination))
        })
        .collect();
    let mut printed = Vec::new();
    for (&page, stream) in pages.iter().zip(&streams) {
        let content = content(stream);
        let dictionary = dictionary(objects[page - 1]);
        let resources: Vec<_> = dictionary
            .split_once("/Font <<")
            .unwrap()
            .1
            .split_once(">>")
            .unwrap()
            .0
            .split_whitespace()
            .collect();
        let fonts: BTreeMap<_, _> = resources
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| (entry[0], unicode_map(&objects, entry[1].parse().unwrap())))
            .collect();
        for (index, paint) in content
            .paints
            .iter()
            .enumerate()
            .filter(|(_, paint)| paint.size == SIZE && !paint.positioned)
        {
            let map = &fonts[paint.font.as_str()];
            let text = paint
                .ids
                .iter()
                .map(|cid| map[cid].as_str())
                .collect::<String>();
            let Ok(number) = text.trim().parse::<usize>() else {
                continue;
            };
            let annotation = annotation_at(&objects, page, paint);
            let target = destination(self::dictionary(objects[annotation - 1])).unwrap();
            assert_eq!(
                pages.iter().position(|&id| id == target.page).unwrap() + 1,
                number
            );
            let scope = content
                .scopes
                .iter()
                .find(|scope| scope.paints.contains(&index))
                .unwrap();
            let title = scope
                .text
                .strip_suffix(text.trim())
                .unwrap()
                .trim_end_matches([' ', '.']);
            assert!(
                outlines
                    .iter()
                    .any(|entry| entry.0 == title && entry.1 == target),
                "{title}: {target:?}"
            );
            for &part in &scope.paints {
                let link = annotation_at(&objects, page, &content.paints[part]);
                assert_eq!(
                    destination(self::dictionary(objects[link - 1])).unwrap(),
                    target
                );
            }
            assert!(self::dictionary(objects[annotation - 1]).contains("/StructParent "));
            assert!(
                objects
                    .iter()
                    .map(|object| self::dictionary(object))
                    .any(|dict| {
                        dict.contains("/S /Link")
                            && dict.contains(&format!("/Obj {annotation} 0 R"))
                    }),
                "the page-number annotation belongs to a tagged Link"
            );
            let right = opts.theme.page.size.width_pt - opts.theme.page.margins.right_pt;
            assert!((paint.x + source_width(&text) - right).abs() < 0.02);
            printed.push(number);
        }
    }
    assert_eq!(
        printed.len(),
        24,
        "one chapter and one subsection row per source"
    );
    assert!(printed.contains(&9) && printed.contains(&10));
    assert_eq!(
        pdf,
        renderer
            .render_pdf_with_options(&opts, PdfASettings::OFF)
            .unwrap()
    );
}

#[test]
fn toc_only_directional_titles_keep_strict_publication_and_verification_admission() {
    for title in ["a\u{2067}ب\u{2069}", "ب\u{05d0}", "ع", "a\u{206a}b"] {
        let renderer = BookRenderer::new(&[BookInput {
            path: "one.md".into(),
            source: format!("---\ntitle: {title}\n---\n# ab\n"),
        }])
        .unwrap();
        let mut opts = options();
        renderer
            .render_pdf_with_options(&opts, PdfASettings::OFF)
            .unwrap();
        opts.toc = true;
        let publication = renderer
            .render_pdf_with_options(&opts, PdfASettings::OFF)
            .unwrap_err()
            .to_string();
        let verification = renderer
            .verify_pdf_with_options(&opts, PdfASettings::OFF)
            .unwrap_err()
            .to_string();
        assert!(
            publication.contains("PDF bidirectional text"),
            "{title}: {publication}"
        );
        assert_eq!(publication, verification, "{title}");
    }
    let renderer = BookRenderer::new(&[BookInput {
        path: "one.md".into(),
        source: "---\ntitle: بَب\n---\n# ab\n".into(),
    }])
    .unwrap();
    let opts = PdfOptions {
        toc: true,
        ..PdfOptions::default()
    };
    let error = renderer
        .render_pdf_with_options(&opts, PdfASettings::OFF)
        .unwrap_err()
        .to_string();
    assert!(error.contains("PDF bidirectional text"), "{error}");
}

#[test]
fn directional_toc_emit_modes_match_and_ordinary_contents_keep_legacy_text() {
    let document = parse_markdown("[[TOC]]\n\n# a بَب fi\n\n## لا ab\n\n### ١٢.٣\n");
    let opts = options();
    let expected = render_pdf_document(&document, &opts).unwrap();
    for emit in [PdfEmitOptions::default(), PdfEmitOptions::monolithic()] {
        assert_eq!(
            expected,
            render_pdf_document_emitted(&document, &opts, emit).unwrap()
        );
    }
    let source = "[[TOC]]\n\n# Latin fi\n\n## Ω Привет 中文\n";
    let ordinary = render_pdf(source, &PdfOptions::default()).unwrap();
    assert!(
        pdf_content::page_content_streams(&ordinary)
            .iter()
            .all(|stream| !stream.contains("/ActualText"))
    );
}

#[test]
fn tall_arabic_marks_reserve_ink_before_toc_pagination() {
    let title = format!("ب{}", "َ".repeat(10)).repeat(24);
    let renderer = BookRenderer::new(&[BookInput {
        path: "one.md".into(),
        source: format!("---\ntitle: {title}\n---\n# ab\n"),
    }])
    .unwrap();
    let mut opts = narrow_options(64.0);
    opts.theme.page.size.height_pt = 160.0;
    opts.toc = true;
    let pdf = renderer
        .render_pdf_with_options(&opts, PdfASettings::OFF)
        .unwrap();
    let report = renderer
        .verify_pdf_with_options(&opts, PdfASettings::OFF)
        .unwrap();
    let streams = pdf_content::page_content_streams(&pdf);
    assert_eq!(streams.len(), report.layout.page_count);
    let mut rows = 0;
    for stream in &streams {
        let content = content(stream);
        let ranges: Vec<_> = content
            .scopes
            .iter()
            .filter(|scope| scope.text.contains('\u{064e}'))
            .map(|scope| {
                let y: Vec<_> = scope
                    .paints
                    .iter()
                    .map(|&index| content.paints[index].y)
                    .collect();
                let low = y.iter().copied().reduce(f32::min).unwrap();
                let high = y.iter().copied().reduce(f32::max).unwrap();
                assert!(high - low > SIZE, "the marks exceed ordinary line leading");
                assert!(low >= opts.theme.page.margins.bottom_pt - 0.02);
                assert!(
                    high <= opts.theme.page.size.height_pt - opts.theme.page.margins.top_pt + 0.02
                );
                (low, high)
            })
            .collect();
        assert!(
            ranges.windows(2).all(|pair| pair[0].0 > pair[1].1),
            "a continued TOC row's marks cannot cross the preceding baseline: {ranges:?}"
        );
        rows += ranges.len();
    }
    assert!(rows >= 3);
}
