//! Navigation regressions inspect the emitted PDF, including its real xref,
//! outline relationships, annotation destinations, and selectable TOC text.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};

use franken_markdown::book::{BookInput, BookRenderer};
use franken_markdown::{
    Block, PdfASettings, PdfEmitOptions, PdfOptions, PdfPageEmission, parse_markdown, render_pdf,
    render_pdf_document, render_pdf_document_emitted, render_pdf_emitted,
};

#[path = "support/pdf_content.rs"]
mod pdf_content;

#[path = "support/book_chapters.rs"]
mod book_chapters;

struct Objects<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    xref: usize,
}

impl<'a> Objects<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let marker = b"startxref\n";
        let at = bytes
            .windows(marker.len())
            .rposition(|p| p == marker)
            .unwrap();
        let xref: usize = std::str::from_utf8(&bytes[at + marker.len()..])
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut lines = std::str::from_utf8(&bytes[xref..]).unwrap().lines();
        assert_eq!(lines.next(), Some("xref"));
        let header: Vec<_> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(header[0], "0");
        let count: usize = header[1].parse().unwrap();
        let mut offsets = vec![0];
        assert_eq!(lines.next().unwrap().trim(), "0000000000 65535 f");
        for id in 1..count {
            let row: Vec<_> = lines.next().unwrap().split_whitespace().collect();
            assert_eq!(&row[1..], &["00000", "n"]);
            let offset: usize = row[0].parse().unwrap();
            assert!(offset < xref);
            assert!(bytes[offset..].starts_with(format!("{id} 0 obj\n").as_bytes()));
            offsets.push(offset);
        }
        assert_eq!(lines.next(), Some("trailer"));
        Self {
            bytes,
            offsets,
            xref,
        }
    }

    fn body(&self, id: usize) -> &'a [u8] {
        let start = self.offsets[id];
        let end = self
            .offsets
            .iter()
            .copied()
            .filter(|&at| at > start)
            .min()
            .unwrap_or(self.xref);
        let header = format!("{id} 0 obj\n");
        &self.bytes[start + header.len()..end]
    }

    fn dictionary(&self, id: usize) -> &'a str {
        let body = self.body(id);
        let end = body
            .windows(8)
            .position(|p| p == b"\nstream\n")
            .unwrap_or(body.len());
        std::str::from_utf8(&body[..end]).unwrap()
    }

    fn stream(&self, id: usize) -> String {
        let body = self.body(id);
        let at = body.windows(8).position(|p| p == b"\nstream\n").unwrap();
        let dict = self.dictionary(id);
        let length = integer(dict, "/Length ").unwrap();
        let payload = &body[at + 8..at + 8 + length];
        let bytes = if dict.contains("/FlateDecode") {
            franken_markdown::zlib_decompress(payload, 1 << 24).unwrap()
        } else {
            assert!(!dict.contains("/Filter"));
            payload.to_vec()
        };
        String::from_utf8(bytes).unwrap()
    }

    fn pages(&self) -> Vec<usize> {
        let catalog = self.dictionary(1);
        let pages = self.dictionary(integer(catalog, "/Pages ").unwrap());
        references(pages, "/Kids [")
    }
}

// The fixtures use simple ASCII dictionary values. Object boundaries always
// come from xref, never a search inside compressed or embedded font bytes.
fn integer(dictionary: &str, key: &str) -> Option<usize> {
    dictionary
        .split_once(key)?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn references(dictionary: &str, key: &str) -> Vec<usize> {
    let Some((_, tail)) = dictionary.split_once(key) else {
        return Vec::new();
    };
    let fields: Vec<_> = tail.split_once(']').unwrap().0.split_whitespace().collect();
    assert_eq!(fields.len() % 3, 0);
    fields
        .as_chunks::<3>()
        .0
        .iter()
        .map(|fields| {
            assert_eq!(&fields[1..], &["0", "R"]);
            fields[0].parse().unwrap()
        })
        .collect()
}

/// Inspect only annotation objects reached through the actual xref. Decode
/// their PDF literal strings independently of the renderer's URI encoder.
fn external_uri_targets(bytes: &[u8]) -> Vec<String> {
    let objects = Objects::new(bytes);
    (1..objects.offsets.len())
        .filter_map(|id| {
            let dictionary = objects.dictionary(id);
            if !dictionary.contains("/Type /Annot /Subtype /Link") {
                return None;
            }
            let (_, tail) = dictionary.split_once("/S /URI /URI ")?;
            let encoded = tail.as_bytes();
            assert_eq!(
                encoded.first(),
                Some(&b'('),
                "URI actions require ASCII URI bytes, not a Unicode PDF text string: {dictionary}"
            );
            let mut uri = Vec::new();
            let mut index = 1;
            loop {
                let byte = encoded[index];
                index += 1;
                match byte {
                    b')' => break,
                    b'\\' => {
                        let escaped = encoded[index];
                        index += 1;
                        assert!(matches!(escaped, b'(' | b')' | b'\\'));
                        uri.push(escaped);
                    }
                    _ => uri.push(byte),
                }
            }
            assert!(uri.iter().all(|byte| (0x21..=0x7e).contains(byte)));
            Some(String::from_utf8(uri).unwrap())
        })
        .collect()
}

#[test]
fn unicode_uri_actions_encode_utf8_without_changing_pdf_metadata() {
    let source = "[Unicode](https://example.com/café/中文/😀?q=naïve&mode=read#résumé)\n\n\
                  [Encoded](https://example.com/a%20b/%e2%82%ac?x=%25&y=%2F)\n\n\
                  [Spaces](<https://example.com/a b?x=a&y=b>)";
    let expected = vec![
        "https://example.com/caf%C3%A9/%E4%B8%AD%E6%96%87/%F0%9F%98%80?q=na%C3%AFve&mode=read#r%C3%A9sum%C3%A9",
        "https://example.com/a%20b/%e2%82%ac?x=%25&y=%2F",
        "https://example.com/a%20b?x=a&y=b",
    ];
    let options = PdfOptions {
        title: Some("Café 😺".into()),
        author: Some("Zoë".into()),
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    let document = parse_markdown(source);
    let chunked = render_pdf_document(&document, &options).unwrap();
    let monolithic = render_pdf_document_emitted(
        &document,
        &options,
        PdfEmitOptions {
            emission: PdfPageEmission::Monolithic,
            ..PdfEmitOptions::default()
        },
    )
    .unwrap();
    assert_eq!(chunked, monolithic);
    for bytes in [
        chunked,
        franken_markdown::render_pdf_pdfa(source, &options, PdfASettings::a2b_strict()).unwrap(),
    ] {
        assert_eq!(external_uri_targets(&bytes), expected);
        let objects = Objects::new(&bytes);
        let info = (1..objects.offsets.len())
            .map(|id| objects.dictionary(id))
            .find(|dictionary| dictionary.contains("/Producer "))
            .unwrap();
        assert!(
            objects
                .dictionary(1)
                .contains("/ViewerPreferences << /DisplayDocTitle true >>")
        );
        assert!(info.contains("/Title <FEFF00430061006600E90020D83DDE3A>"));
        assert!(info.contains("/Author <FEFF005A006F00EB>"));
    }
    let browser = franken_markdown::wasm::render_pdf(
        source,
        &franken_markdown::wasm::WasmRenderOptions::default(),
    )
    .unwrap();
    assert_eq!(external_uri_targets(&browser.bytes), expected);
}

#[test]
fn pdf_viewer_uses_its_default_when_there_is_no_display_title() {
    for title in [None, Some("  ".to_owned())] {
        let opts = PdfOptions {
            title,
            ..PdfOptions::default()
        };
        let bytes = render_pdf("Untitled body", &opts).unwrap();
        assert!(
            !Objects::new(&bytes)
                .dictionary(1)
                .contains("/DisplayDocTitle")
        );
    }
}

#[test]
fn uri_actions_preserve_reserved_syntax_and_encode_invalid_uri_bytes() {
    let cases = [
        (
            "https://[::1]/()!$&'*+,;=:@[]~._-?q=%e2%82%ac#frag",
            "https://[::1]/()!$&'*+,;=:@[]~._-?q=%e2%82%ac#frag",
        ),
        (
            "mailto:zoë@example.com?subject=café",
            "mailto:zo%C3%AB@example.com?subject=caf%C3%A9",
        ),
        (
            "guide/café.md#résumé",
            "guide/caf%C3%A9.md#r%C3%A9sum%C3%A9",
        ),
        (
            "https://example.com/%zz/%/%2",
            "https://example.com/%25zz/%25/%252",
        ),
        (
            "https://example.com/\0\t\n\r\u{7f} \\\"<>`{}|^",
            "https://example.com/%00%09%0A%0D%7F%20%5C%22%3C%3E%60%7B%7D%7C%5E",
        ),
    ];
    let document = franken_markdown::Document {
        blocks: cases
            .iter()
            .map(|(uri, _)| {
                Block::Paragraph(vec![franken_markdown::Inline::Link {
                    dest: (*uri).into(),
                    title: None,
                    content: vec![franken_markdown::Inline::Text("Link".into())],
                }])
            })
            .collect(),
    };
    let pdf = render_pdf_document(&document, &PdfOptions::default()).unwrap();
    let expected: Vec<_> = cases.iter().map(|(_, expected)| *expected).collect();
    assert_eq!(external_uri_targets(&pdf), expected);
}

#[test]
fn unicode_uri_encoding_keeps_internal_destinations_and_url_policy() {
    let source = "# Café\n\n[Inside](#caf%C3%A9) [Outside](https://example.com/café)\n\n\
                  [Script](javascript:alert) [File](file:///tmp/café) [Data](data:text/plain,café)";
    let bytes = render_pdf(source, &PdfOptions::default()).unwrap();
    assert_eq!(
        external_uri_targets(&bytes),
        ["https://example.com/caf%C3%A9"]
    );
    let objects = Objects::new(&bytes);
    let annotations: Vec<_> = (1..objects.offsets.len())
        .map(|id| objects.dictionary(id))
        .filter(|dictionary| dictionary.contains("/Type /Annot /Subtype /Link"))
        .collect();
    assert_eq!(annotations.len(), 2);
    assert_eq!(
        annotations
            .iter()
            .filter(|dictionary| dictionary.contains("/Dest ["))
            .count(),
        1
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Destination {
    page: usize,
    y: f64,
}

fn destination(dictionary: &str) -> Option<Destination> {
    let fields: Vec<_> = dictionary
        .split_once("/Dest [")?
        .1
        .split_once(']')?
        .0
        .split_whitespace()
        .collect();
    assert_eq!(&fields[1..5], &["0", "R", "/XYZ", "null"]);
    assert_eq!(fields[6], "null");
    Some(Destination {
        page: fields[0].parse().unwrap(),
        y: fields[5].parse().unwrap(),
    })
}

#[derive(Debug)]
struct Bookmark {
    id: usize,
    title: String,
    destination: Destination,
}

fn outline(objects: &Objects<'_>) -> (usize, Vec<Bookmark>) {
    fn siblings(
        objects: &Objects<'_>,
        parent: usize,
        seen: &mut BTreeSet<usize>,
        out: &mut Vec<Bookmark>,
    ) -> usize {
        let parent_dictionary = objects.dictionary(parent);
        let Some(first) = integer(parent_dictionary, "/First ") else {
            assert!(integer(parent_dictionary, "/Last ").is_none());
            assert!(integer(parent_dictionary, "/Count ").is_none());
            return 0;
        };
        let mut current = Some(first);
        let mut previous = None;
        let mut descendants = 0;
        while let Some(id) = current {
            assert!(
                seen.insert(id),
                "outline cycle or multiply-owned child {id}"
            );
            let dictionary = objects.dictionary(id);
            assert_eq!(integer(dictionary, "/Parent "), Some(parent));
            assert_eq!(integer(dictionary, "/Prev "), previous);
            let title = dictionary
                .split_once("/Title (")
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0;
            out.push(Bookmark {
                id,
                title: title.to_owned(),
                destination: destination(dictionary).unwrap(),
            });
            descendants += 1 + siblings(objects, id, seen, out);
            previous = Some(id);
            current = integer(dictionary, "/Next ");
        }
        assert_eq!(integer(parent_dictionary, "/Last "), previous);
        assert_eq!(
            integer(parent_dictionary, "/Count "),
            Some(descendants),
            "all bookmark descendants are initially open"
        );
        descendants
    }

    let root = integer(objects.dictionary(1), "/Outlines ").unwrap();
    assert!(objects.dictionary(root).contains("/Type /Outlines "));
    let mut seen = BTreeSet::new();
    let mut bookmarks = Vec::new();
    siblings(objects, root, &mut seen, &mut bookmarks);
    let emitted: BTreeSet<_> = (1..objects.offsets.len())
        .filter(|&id| {
            let dictionary = objects.dictionary(id);
            dictionary.contains("/Title ") && destination(dictionary).is_some()
        })
        .collect();
    assert_eq!(seen, emitted, "no orphan bookmark objects");
    (root, bookmarks)
}

fn assert_tree(
    objects: &Objects<'_>,
    titles: &[&str],
    parents: &[Option<usize>],
    descendants: &[usize],
) -> Vec<Bookmark> {
    let (root, bookmarks) = outline(objects);
    assert_eq!(
        bookmarks
            .iter()
            .map(|b| b.title.as_str())
            .collect::<Vec<_>>(),
        titles
    );
    assert_eq!(parents.len(), bookmarks.len());
    assert_eq!(descendants.len(), bookmarks.len());
    for (index, bookmark) in bookmarks.iter().enumerate() {
        let dictionary = objects.dictionary(bookmark.id);
        let expected_parent = parents[index].map_or(root, |parent| bookmarks[parent].id);
        assert_eq!(
            integer(dictionary, "/Parent "),
            Some(expected_parent),
            "parent of {}",
            bookmark.title
        );
        assert_eq!(
            integer(dictionary, "/Count "),
            (descendants[index] != 0).then_some(descendants[index])
        );
    }
    bookmarks
}

fn annotation_destinations(objects: &Objects<'_>) -> Vec<Destination> {
    objects
        .pages()
        .into_iter()
        .flat_map(|page| {
            references(objects.dictionary(page), "/Annots [")
                .into_iter()
                .filter_map(|id| {
                    let dictionary = objects.dictionary(id);
                    assert!(dictionary.contains("/Subtype /Link"));
                    destination(dictionary)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn unicode_map(objects: &Objects<'_>, font: usize) -> BTreeMap<u16, String> {
    let cmap = objects.stream(integer(objects.dictionary(font), "/ToUnicode ").unwrap());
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
        let glyph = u16::from_str_radix(fields[0].trim_matches(['<', '>']), 16).unwrap();
        let hex = fields[1].trim_matches(['<', '>']);
        let units: Vec<_> = hex
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
            .collect();
        map.insert(glyph, String::from_utf16(&units).unwrap());
    }
    assert!(!map.is_empty());
    map
}

struct PaintedRun {
    page: usize,
    x: f64,
    y: f64,
    size: f64,
    text: String,
}

fn painted_content_runs(
    content: &str,
    fonts: &BTreeMap<&str, BTreeMap<u16, String>>,
    page: usize,
) -> Vec<PaintedRun> {
    let mut runs = Vec::new();
    let mut pending: Option<PaintedRun> = None;
    let flush = |pending: &mut Option<PaintedRun>, runs: &mut Vec<PaintedRun>| {
        if let Some(run) = pending.take() {
            runs.push(run);
        }
    };
    let mut inside_text = false;
    let mut font = None;
    let mut size = 0.0;
    let (mut x, mut y) = (0.0, 0.0);
    let mut mode = 0;
    for operation in pdf_content::operations(content) {
        match operation.operator {
            "BT" => {
                assert!(!inside_text);
                inside_text = true;
                (x, y) = (0.0, 0.0);
            }
            "ET" => {
                assert!(inside_text);
                flush(&mut pending, &mut runs);
                inside_text = false;
            }
            "Tf" => {
                assert_eq!(operation.operands.len(), 2);
                flush(&mut pending, &mut runs);
                font = Some(&fonts[operation.operands[0]]);
                size = operation.operands[1].parse().unwrap();
            }
            "Tr" => {
                assert_eq!(operation.operands.len(), 1);
                flush(&mut pending, &mut runs);
                mode = operation.operands[0].parse::<u8>().unwrap();
            }
            "Tm" => {
                assert!(inside_text);
                assert_eq!(operation.operands.len(), 6);
                flush(&mut pending, &mut runs);
                x = operation.operands[4].parse().unwrap();
                y = operation.operands[5].parse().unwrap();
            }
            "Tj" | "TJ" => {
                assert!(inside_text);
                // A semantic label/body boundary may split one text show into
                // several continuing shows without changing its text matrix.
                // Keep that painted segment together, independent of newlines
                // and BDC/EMC, and decode only the actual show operands.
                let glyphs = pdf_content::glyph_ids(&operation);
                if mode != 3 && !glyphs.is_empty() {
                    let run = pending.get_or_insert_with(|| PaintedRun {
                        page,
                        x,
                        y,
                        size,
                        text: String::new(),
                    });
                    for id in glyphs {
                        run.text.push_str(&font.unwrap()[&id]);
                    }
                }
            }
            _ => {}
        }
    }
    assert!(!inside_text, "complete PDF text objects");
    runs
}

fn painted_runs(objects: &Objects<'_>) -> Vec<PaintedRun> {
    let mut runs = Vec::new();
    for page in objects.pages() {
        let dictionary = objects.dictionary(page);
        let resources: Vec<_> = dictionary
            .split_once("/Font <<")
            .unwrap()
            .1
            .split_once(">>")
            .unwrap()
            .0
            .split_whitespace()
            .collect();
        assert_eq!(resources.len() % 4, 0);
        let fonts: BTreeMap<_, _> = resources
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| (entry[0], unicode_map(objects, entry[1].parse().unwrap())))
            .collect();
        let content = objects.stream(integer(dictionary, "/Contents ").unwrap());
        runs.extend(painted_content_runs(&content, &fonts, page));
    }
    runs
}

#[test]
fn painted_text_reader_keeps_continuing_shows_across_semantic_marks() {
    let fonts = BTreeMap::from([(
        "/F1",
        BTreeMap::from([
            (1, "¹ ".into()),
            (2, "FIRSTNOTE.".into()),
            (3, "Next".into()),
        ]),
    )]);
    let content = concat!(
        "BT /F1 9 Tf 1 0 0 1 40 80 Tm\n",
        "/Lbl <</MCID 0>> BDC /Span <</ActualText <FEFF00B9>>> BDC\n",
        "[<0001>] TJ EMC EMC\n",
        "/P <</MCID 1>> BDC /Span <</ActualText (not CID text)>> BDC\n",
        "[<0002> -25] TJ EMC EMC ET\n",
        "BT 3 Tr 1 0 0 1 50 90 Tm <0003> Tj 0 Tr ET\n",
        "BT 1 0 0 1 60 100 Tm <0003> Tj\n",
        "1 0 0 1 70 110 Tm <0002> Tj ET\n",
    );
    let runs = painted_content_runs(content, &fonts, 7);
    assert_eq!(runs.len(), 3);
    for (run, (x, y, text)) in runs.iter().zip([
        (40.0, 80.0, "¹ FIRSTNOTE."),
        (60.0, 100.0, "Next"),
        (70.0, 110.0, "FIRSTNOTE."),
    ]) {
        assert_eq!(run.page, 7);
        assert_eq!((run.x, run.y, run.size), (x, y, 9.0));
        assert_eq!(run.text, text);
    }
}

/// Match painted titles to actual clickable rectangles, then independently
/// resolve their page numbers through the PDF's page tree and destinations.
fn assert_one_toc_row_per_heading(objects: &Objects<'_>, titles: &[&str]) {
    let (_, headings) = outline(objects);
    let runs = painted_runs(objects);
    let pages = objects.pages();
    for title in titles {
        let heading = headings
            .iter()
            .find(|heading| heading.title == *title)
            .unwrap();
        let toc: Vec<_> = runs
            .iter()
            .filter(|run| {
                run.text == *title
                    && references(objects.dictionary(run.page), "/Annots [")
                        .into_iter()
                        .any(|id| {
                            let dict = objects.dictionary(id);
                            if destination(dict) != Some(heading.destination) {
                                return false;
                            }
                            let rect: Vec<f64> = dict
                                .split_once("/Rect [")
                                .unwrap()
                                .1
                                .split_once(']')
                                .unwrap()
                                .0
                                .split_whitespace()
                                .map(|value| value.parse().unwrap())
                                .collect();
                            run.x >= rect[0] - 0.02
                                && run.x <= rect[2] + 0.02
                                && run.y >= rect[1]
                                && run.y <= rect[3]
                        })
            })
            .collect();
        assert_eq!(toc.len(), 1, "one document TOC entry for {title}");
        let printed_page = runs
            .iter()
            .filter(|run| run.page == toc[0].page && (run.y - toc[0].y).abs() < 0.01)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        let actual_page = pages
            .iter()
            .position(|&page| page == heading.destination.page)
            .unwrap()
            + 1;
        assert_eq!(
            printed_page.text,
            actual_page.to_string(),
            "TOC page for {title}"
        );
    }
}

#[test]
fn automatic_toc_is_owned_once_across_quotes_lists_and_page_notes() {
    let source = "# Main\n\n> ## Quoted\n> Quoted text.\n\n- ### Listed\n\n## End\n\nCitation.[^n]\n\n[^n]: ### Notehead\n\n    Note body.\n";
    for optimal_pagination in [false, true] {
        let options = PdfOptions {
            toc: true,
            optimal_pagination,
            ..PdfOptions::default()
        };
        let pdf = render_pdf(source, &options).unwrap();
        let objects = Objects::new(&pdf);
        assert_one_toc_row_per_heading(&objects, &["Main", "Quoted", "Listed", "End"]);
        let runs = painted_runs(&objects);
        assert_eq!(runs.iter().filter(|run| run.text == "Notehead").count(), 1);
        assert_eq!(
            pdf,
            render_pdf_emitted(
                source,
                &options,
                PdfEmitOptions {
                    emission: PdfPageEmission::Monolithic,
                    ..Default::default()
                }
            )
            .unwrap()
        );
    }
}

#[test]
fn nested_toc_markers_render_at_their_requested_location_with_both_flag_states() {
    for marker in [
        "> [[TOC:2]]\n",
        "- [[TOC:2]]\n",
        "- Intro.\n\n  [[TOC:2]]\n",
        "> - [[TOC:2]]\n",
    ] {
        let source = format!("# Main\n\n{marker}\n## End\n\n### Hidden\n");
        for toc in [false, true] {
            let pdf = render_pdf(
                &source,
                &PdfOptions {
                    toc,
                    ..PdfOptions::default()
                },
            )
            .unwrap();
            let objects = Objects::new(&pdf);
            assert_one_toc_row_per_heading(&objects, &["Main", "End"]);
            let runs = painted_runs(&objects);
            assert_eq!(runs.iter().filter(|run| run.text == "Hidden").count(), 1);
            assert!(!runs.iter().any(|run| run.text.contains("TOC")));
        }
    }
}

#[test]
fn automatic_toc_starts_at_a_nested_first_heading_and_keeps_default_placement_bytes() {
    for first in ["> ## First\n> Body.\n", "- ## First\n\n  Body.\n"] {
        let source = format!("{first}\n# Last\n");
        let pdf = render_pdf(
            &source,
            &PdfOptions {
                toc: true,
                ..PdfOptions::default()
            },
        )
        .unwrap();
        assert_one_toc_row_per_heading(&Objects::new(&pdf), &["First", "Last"]);
    }
    let ordinary = "# Main\n\nBody.\n\n## End\n";
    let automatic = render_pdf(
        ordinary,
        &PdfOptions {
            toc: true,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let explicit = render_pdf(&format!("[[TOC]]\n\n{ordinary}"), &PdfOptions::default()).unwrap();
    assert_eq!(
        automatic, explicit,
        "ordinary automatic placement remains the explicit front TOC"
    );
}

#[test]
fn a_leading_note_marker_survives_numbering_and_uses_body_destinations() {
    let source = "# Main\n\nCitation.[^n]\n\n[^n]: [[TOC:1]]\n\n    Note body.\n";
    let pdf = render_pdf(source, &PdfOptions::default()).unwrap();
    let objects = Objects::new(&pdf);
    assert_one_toc_row_per_heading(&objects, &["Main"]);
    let runs = painted_runs(&objects);
    let painted: String = runs.iter().map(|run| run.text.as_str()).collect();
    assert!(painted.contains('¹'), "the note label remains visible");
    assert!(
        !painted.contains("TOC"),
        "numbering must not destroy marker recognition"
    );
}

#[test]
fn bookmarks_preserve_real_heading_hierarchy_and_skipped_levels() {
    let source = "#### Preface\n\n# Alpha\n\n### Deep\n\n###### Leaf\n\n## Middle\n\n#### Detail\n\n# Beta\n\n## Child\n";
    let options = PdfOptions::default();
    let pdf = render_pdf(source, &options).unwrap();
    let objects = Objects::new(&pdf);
    assert_tree(
        &objects,
        &[
            "Preface", "Alpha", "Deep", "Leaf", "Middle", "Detail", "Beta", "Child",
        ],
        &[
            None,
            None,
            Some(1),
            Some(2),
            Some(1),
            Some(4),
            None,
            Some(6),
        ],
        &[0, 4, 1, 0, 1, 0, 1, 0],
    );
    assert_eq!(pdf, render_pdf(source, &options).unwrap());
    assert_eq!(
        pdf,
        render_pdf_emitted(
            source,
            &options,
            PdfEmitOptions {
                emission: PdfPageEmission::Monolithic,
                ..Default::default()
            }
        )
        .unwrap()
    );
}

#[test]
fn alert_labels_do_not_capture_real_heading_fragments_or_duplicate_slugs() {
    let source = "> [!NOTE]\n> Context survives.\n\n[first](#note) [literal](#note-2) [duplicate](#note-3)\n\n# Note\n\nFirst section.\n\n# Note-2\n\nLiteral suffix.\n\n# Note\n\nDuplicate section.\n\n> [!WARNING]\n> Caution survives.\n\n# Warning\n\n[warning](#warning)\n";
    let pdf = render_pdf(source, &PdfOptions::default()).unwrap();
    let objects = Objects::new(&pdf);
    let headings = assert_tree(
        &objects,
        &["Note", "Note-2", "Note", "Warning"],
        &[None; 4],
        &[0; 4],
    );
    assert_eq!(
        annotation_destinations(&objects),
        headings.iter().map(|h| h.destination).collect::<Vec<_>>()
    );
    let painted: String = painted_runs(&objects)
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(
        painted.contains("Context") && painted.contains("Caution"),
        "alert bodies remain painted"
    );
}

#[test]
fn alert_only_documents_have_no_invented_bookmarks() {
    let pdf = render_pdf("> [!NOTE]\n> Still visible.\n", &PdfOptions::default()).unwrap();
    let objects = Objects::new(&pdf);
    assert!(integer(objects.dictionary(1), "/Outlines ").is_none());
    let painted: String = painted_runs(&objects)
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(painted.contains("Note") && painted.contains("Still"));
}

#[test]
fn heading_names_resembling_footnote_ids_keep_bookmarks_and_book_targets() {
    // This is an ordinary source heading, with no footnote definitions. Its
    // generated slug happens to resemble the renderer's private note IDs.
    let source = "# fmd fn 1\n\n[local](#fmd-fn-1)\n";
    let options = PdfOptions::default();
    let pdf = render_pdf(source, &options).unwrap();
    let objects = Objects::new(&pdf);
    let headings = assert_tree(&objects, &["fmd fn 1"], &[None], &[0]);
    assert_eq!(annotation_destinations(&objects), [headings[0].destination]);

    let book = BookRenderer::new(&[
        BookInput {
            path: "guide/prefix.md".into(),
            source: source.into(),
        },
        BookInput {
            path: "guide/end.md".into(),
            source: "# End\n\n[return](prefix.md#fmd-fn-1)\n".into(),
        },
    ])
    .unwrap();
    let pdf = book
        .render_pdf_with_options(&options, PdfASettings::OFF)
        .unwrap();
    let objects = Objects::new(&pdf);
    let headings = assert_tree(&objects, &["fmd fn 1", "End"], &[None, None], &[0, 0]);
    assert_eq!(
        annotation_destinations(&objects),
        [headings[0].destination; 2]
    );
}

#[test]
fn toc_printed_pages_and_links_use_real_headings_after_alerts() {
    let mut document = parse_markdown(
        "[[TOC]]\n\n> [!NOTE]\n> Early context.\n\n> [!WARNING]\n> Early caution.\n",
    );
    document.blocks.push(Block::PageBreak);
    document
        .blocks
        .extend(parse_markdown("# Note\n\nSection text.\n\n## Child\n\nChild text.\n").blocks);
    document.blocks.push(Block::PageBreak);
    document
        .blocks
        .extend(parse_markdown("# Warning\n\nLater section.\n").blocks);
    let options = PdfOptions::default();
    let pdf = render_pdf_document(&document, &options).unwrap();
    let objects = Objects::new(&pdf);
    let headings = assert_tree(
        &objects,
        &["Note", "Child", "Warning"],
        &[None, Some(0), None],
        &[1, 0, 0],
    );
    let pages = objects.pages();
    assert_eq!(
        pages.len(),
        3,
        "explicit chapter breaks exercise page numbers"
    );
    assert_eq!(
        headings
            .iter()
            .map(|h| h.destination.page)
            .collect::<Vec<_>>(),
        [pages[1], pages[1], pages[2]]
    );
    let runs = painted_runs(&objects);
    let annotations = references(objects.dictionary(pages[0]), "/Annots [");
    for heading in &headings {
        let title = runs
            .iter()
            .find(|run| {
                run.page == pages[0]
                    && run.text == heading.title
                    && annotations.iter().any(|&id| {
                        let dictionary = objects.dictionary(id);
                        if destination(dictionary) != Some(heading.destination) {
                            return false;
                        }
                        let rect: Vec<f64> = dictionary
                            .split_once("/Rect [")
                            .unwrap()
                            .1
                            .split_once(']')
                            .unwrap()
                            .0
                            .split_whitespace()
                            .map(|value| value.parse().unwrap())
                            .collect();
                        run.x >= rect[0] - 0.02
                            && run.x <= rect[2] + 0.02
                            && run.y >= rect[1]
                            && run.y <= rect[3]
                    })
            })
            .unwrap_or_else(|| panic!("no correctly linked TOC title for {}", heading.title));
        let page_number = runs
            .iter()
            .filter(|run| run.page == title.page && (run.y - title.y).abs() < 0.01)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        let expected = pages
            .iter()
            .position(|&page| page == heading.destination.page)
            .unwrap()
            + 1;
        assert_eq!(
            page_number.text,
            expected.to_string(),
            "printed TOC page for {}",
            heading.title
        );
    }
    assert_eq!(
        pdf,
        render_pdf_document_emitted(
            &document,
            &options,
            PdfEmitOptions {
                emission: PdfPageEmission::Monolithic,
                ..Default::default()
            }
        )
        .unwrap()
    );
}

#[test]
fn book_links_bind_across_alerts_duplicate_titles_and_nested_bookmarks() {
    let input = |path: &str, source: &str| BookInput {
        path: path.into(),
        source: source.into(),
    };
    let book = BookRenderer::new(&[
        input("guide/one.md", "# Same\n\n> [!NOTE]\n> Chapter context.\n\n## Detail\n\n[next](two.md#same) [local](#detail) [deep](two.md#leaf)\n"),
        input("guide/two.md", "> [!WARNING]\n> Second context.\n\n# Same\n\n### Leaf\n\n[back](one.md#same)\n"),
    ]).unwrap();
    let options = PdfOptions::default();
    for settings in [PdfASettings::OFF, PdfASettings::a2b_strict()] {
        let pdf = book.render_pdf_with_options(&options, settings).unwrap();
        let objects = Objects::new(&pdf);
        let headings = assert_tree(
            &objects,
            &["Same", "Detail", "Same", "Same", "Leaf"],
            &[None, Some(0), None, Some(2), Some(3)],
            &[1, 0, 2, 1, 0],
        );
        assert_eq!(
            annotation_destinations(&objects),
            [
                headings[3].destination,
                headings[1].destination,
                headings[4].destination,
                headings[0].destination
            ]
        );
        assert!(
            headings[2].destination.y > headings[3].destination.y,
            "the chapter bookmark includes its leading alert, while #same targets the source heading"
        );
        assert_ne!(headings[0].destination.page, headings[2].destination.page);
        assert!(
            !pdf.windows(b"fmd-book-pdf-nav/".len())
                .any(|bytes| bytes == b"fmd-book-pdf-nav/")
        );
        assert_eq!(
            pdf,
            book.render_pdf_with_options(&options, settings).unwrap()
        );
    }
}

/// Select the actual annotation covering a visible source label, not a link's
/// position in the output list. TOC rows and citation marks can add other links.
fn link_at_run(objects: &Objects<'_>, run: &PaintedRun) -> Destination {
    references(objects.dictionary(run.page), "/Annots [")
        .into_iter()
        .find_map(|id| {
            let dictionary = objects.dictionary(id);
            let rectangle: Vec<f64> = dictionary
                .split_once("/Rect [")?
                .1
                .split_once(']')?
                .0
                .split_whitespace()
                .map(|value| value.parse().unwrap())
                .collect();
            (run.x >= rectangle[0] - 0.02
                && run.x <= rectangle[2] + 0.02
                && run.y >= rectangle[1]
                && run.y <= rectangle[3])
                .then(|| destination(dictionary))
                .flatten()
        })
        .unwrap_or_else(|| panic!("no resolved annotation for {}", run.text))
}

fn run_containing<'a>(runs: &'a [PaintedRun], text: &str) -> &'a PaintedRun {
    runs.iter()
        .find(|run| run.text.contains(text))
        .unwrap_or_else(|| panic!("missing painted text {text}"))
}

fn note_label<'a>(runs: &'a [PaintedRun], body: &str, numeral: &str) -> &'a PaintedRun {
    let body = run_containing(runs, body);
    runs.iter()
        .find(|run| {
            run.page == body.page
                && (run.y - body.y).abs() < 0.01
                && run.x < body.x
                && run.text.trim() == numeral
        })
        .unwrap_or_else(|| panic!("missing note label {numeral} before {}", body.text))
}

fn assert_destination_at_run(destination: Destination, run: &PaintedRun) {
    assert_eq!(
        destination.page, run.page,
        "destination page for {}",
        run.text
    );
    assert!(
        (destination.y - (run.y + run.size * 0.9)).abs() < 0.02,
        "destination {destination:?} must identify the painted citation {} at {}",
        run.text,
        run.y,
    );
}

#[test]
fn footnote_backlinks_choose_first_body_citations_before_earlier_painted_note_citations() {
    let source = "# Study\n\nFIRSTA[^a].\n\nFIRSTB[^b] and REPEATA[^a].\n\n[^a]: ANOTE cites NESTEDB[^b].\n\n[^b]: BNOTE.\n\n[^orphan]: ORPHAN.\n";
    let mut document = parse_markdown(source);
    document.blocks.insert(2, Block::PageBreak);
    for optimal_pagination in [false, true] {
        for toc in [false, true] {
            let options = PdfOptions {
                footnote_backlinks: true,
                optimal_pagination,
                toc,
                metadata_epoch_seconds: Some(0),
                ..Default::default()
            };
            let bytes = render_pdf_document(&document, &options).unwrap();
            let objects = Objects::new(&bytes);
            let runs = painted_runs(&objects);
            let first_a = run_containing(&runs, "FIRSTA");
            let first_b = run_containing(&runs, "FIRSTB");
            let nested_b = run_containing(&runs, "NESTEDB");
            assert_ne!(first_a.page, first_b.page, "the fixture must cross pages");
            assert_eq!(nested_b.page, first_a.page, "the note is painted earlier");
            assert_destination_at_run(
                link_at_run(&objects, note_label(&runs, "ANOTE", "¹")),
                first_a,
            );
            assert_destination_at_run(
                link_at_run(&objects, note_label(&runs, "BNOTE", "²")),
                first_b,
            );
            let (_, bookmarks) = outline(&objects);
            assert_eq!(
                bookmarks
                    .iter()
                    .map(|entry| entry.title.as_str())
                    .collect::<Vec<_>>(),
                ["Study", "Notes"],
                "citation destinations never become bookmarks",
            );
            let ordinary = PdfOptions {
                footnote_backlinks: false,
                ..options.clone()
            };
            let baseline = franken_markdown::verify::verify_pdf(&document, &ordinary).unwrap();
            let linked = franken_markdown::verify::verify_pdf(&document, &options).unwrap();
            assert_eq!(
                linked.pages, baseline.pages,
                "return links preserve all layout geometry"
            );
            assert!(
                linked.anchors_unresolved.is_empty(),
                "{:?}",
                linked.anchors_unresolved
            );
            assert_eq!(bytes, render_pdf_document(&document, &options).unwrap());
            assert_eq!(
                bytes,
                render_pdf_document_emitted(&document, &options, PdfEmitOptions::monolithic())
                    .unwrap(),
            );
        }
    }
}

#[test]
fn footnote_backlinks_follow_note_only_cycles_through_multipage_endnote_fallback() {
    let mut source = String::from(
        "# Evidence\n\nBODYREF[^large].\n\n[^large]: LARGENOTE cites NESTEDREF[^nested].\n\n",
    );
    for index in 0..70 {
        source.push_str(&format!(
            "    Evidence {index} retains its complete explanatory paragraph.\n\n"
        ));
    }
    source.push_str("[^nested]: NESTEDNOTE cycles to the first.[^large]\n\n[^orphan]: ORPHAN.\n");
    let document = parse_markdown(&source);
    let options = PdfOptions {
        footnote_backlinks: true,
        ..Default::default()
    };
    for settings in [PdfASettings::OFF, PdfASettings::a2b_strict()] {
        let bytes =
            franken_markdown::render_pdf_document_pdfa(&document, &options, settings).unwrap();
        let objects = Objects::new(&bytes);
        let runs = painted_runs(&objects);
        assert!(objects.pages().len() >= 3, "the full note must span pages");
        assert_destination_at_run(
            link_at_run(&objects, note_label(&runs, "LARGENOTE", "¹")),
            run_containing(&runs, "BODYREF"),
        );
        assert_destination_at_run(
            link_at_run(&objects, note_label(&runs, "NESTEDNOTE", "²")),
            run_containing(&runs, "NESTEDREF"),
        );
        assert!(
            runs.iter().any(|run| run.text.contains("69")),
            "retain the full note body"
        );
        assert_eq!(
            annotation_destinations(&objects).len(),
            5,
            "three citations and two return links"
        );
        let baseline =
            franken_markdown::verify::verify_pdf(&document, &PdfOptions::default()).unwrap();
        let linked = franken_markdown::verify::verify_pdf(&document, &options).unwrap();
        assert_eq!(linked.pages, baseline.pages);
        assert!(linked.anchors_unresolved.is_empty());
    }
}

#[test]
fn footnote_backlink_in_a_repeated_table_header_returns_to_its_first_occurrence() {
    let mut source = String::from("# Data\n\n| HEADERREF[^n] | Value |\n| --- | --- |\n");
    for index in 0..95 {
        source.push_str(&format!("| Row {index} | {index} |\n"));
    }
    source.push_str("\n[^n]: TABLENOTE.\n");
    for optimal_pagination in [false, true] {
        let options = PdfOptions {
            footnote_backlinks: true,
            optimal_pagination,
            ..Default::default()
        };
        let bytes = render_pdf(&source, &options).unwrap();
        let objects = Objects::new(&bytes);
        let runs = painted_runs(&objects);
        let headers: Vec<_> = runs
            .iter()
            .filter(|run| run.text.contains("HEADERREF"))
            .collect();
        assert!(headers.len() >= 3, "the header must actually repeat");
        let label = note_label(&runs, "TABLENOTE", "¹");
        assert_destination_at_run(link_at_run(&objects, label), headers[0]);
        assert_eq!(label.page, headers[0].page);
        let note = run_containing(&runs, "TABLENOTE");
        let targets = annotation_destinations(&objects);
        assert_eq!(targets.len(), headers.len() + 1);
        for target in targets.iter().filter(|target| target.y < headers[0].y) {
            assert_destination_at_run(*target, note);
        }
    }
}

#[test]
fn book_footnote_reference_fragments_bind_to_citations_with_or_without_return_labels() {
    let book = BookRenderer::new(&[
        BookInput {
            path: "one.md".into(),
            source: "# One\n\nFIRSTCITE[^same].\n\nOTHERCITE[^β].\n\n[Local](#fnref-1) [Next](two.md#fnref-1) [Other](#fnref-2)\n\n[^β]: OTHERNOTE.\n\n[^same]: FIRSTNOTE.\n".into(),
        },
        BookInput {
            path: "two.md".into(),
            source: "# Two\n\nSECONDCITE[^same].\n\n[Return](one.md#fnref-1)\n\n[^same]: SECONDNOTE.\n".into(),
        },
    ]).unwrap();
    for footnote_backlinks in [false, true] {
        for toc in [false, true] {
            let options = PdfOptions {
                footnote_backlinks,
                toc,
                ..Default::default()
            };
            for settings in [PdfASettings::OFF, PdfASettings::a2b_strict()] {
                let bytes = book.render_pdf_with_options(&options, settings).unwrap();
                let objects = Objects::new(&bytes);
                let runs = painted_runs(&objects);
                for (label, citation) in [
                    ("Local", "FIRSTCITE"),
                    ("Next", "SECONDCITE"),
                    ("Other", "OTHERCITE"),
                    ("Return", "FIRSTCITE"),
                ] {
                    assert_destination_at_run(
                        link_at_run(&objects, run_containing(&runs, label)),
                        run_containing(&runs, citation),
                    );
                }
                assert_ne!(
                    run_containing(&runs, "FIRSTCITE").page,
                    run_containing(&runs, "SECONDCITE").page
                );
                if footnote_backlinks {
                    for (body, numeral, citation) in [
                        ("FIRSTNOTE", "¹", "FIRSTCITE"),
                        ("OTHERNOTE", "²", "OTHERCITE"),
                        ("SECONDNOTE", "³", "SECONDCITE"),
                    ] {
                        assert_destination_at_run(
                            link_at_run(&objects, note_label(&runs, body, numeral)),
                            run_containing(&runs, citation),
                        );
                    }
                }
                assert_eq!(
                    bytes,
                    book.render_pdf_with_options(&options, settings).unwrap()
                );
            }
        }
    }
}

#[test]
fn heading_names_cannot_manufacture_footnote_return_destinations() {
    let base = "# fmd fn 9\n\n[Heading](#fmd-fn-9) [Missing](#fmd-fnref-9)\n";
    for with_note in [false, true] {
        let source = if with_note {
            format!("{base}\nREALCITE[^n].\n\n[^n]: REALNOTE.\n")
        } else {
            base.to_string()
        };
        let document = parse_markdown(&source);
        for footnote_backlinks in [false, true] {
            let options = PdfOptions {
                footnote_backlinks,
                ..Default::default()
            };
            let report = franken_markdown::verify::verify_pdf(&document, &options).unwrap();
            assert_eq!(report.anchors_unresolved, ["fmd-fnref-9"]);
            let bytes = render_pdf_document(&document, &options).unwrap();
            let objects = Objects::new(&bytes);
            let runs = painted_runs(&objects);
            let (_, headings) = outline(&objects);
            assert_eq!(
                link_at_run(&objects, run_containing(&runs, "Heading")),
                headings[0].destination
            );
            assert_eq!(
                annotation_destinations(&objects).len(),
                1 + usize::from(with_note) * (1 + usize::from(footnote_backlinks)),
                "only a real note can own a citation destination",
            );
        }
    }
}

#[test]
fn book_navigation_preserves_page_bottom_notes_and_chapter_local_citations() {
    let mut note_positions = Vec::new();
    for with_navigation in [false, true] {
        let navigation = if with_navigation {
            "[Next](two.md#two)\n\n"
        } else {
            ""
        };
        let book = BookRenderer::new(&[
            BookInput {
                path: "one.md".into(),
                source: format!("# One\n\nFIRSTCITE[^1].\n\n{navigation}[^1]: FIRSTNOTE.\n"),
            },
            BookInput {
                path: "two.md".into(),
                source: "# Two\n\nSECONDCITE[^1].\n\n[^1]: SECONDNOTE.\n".into(),
            },
        ])
        .unwrap();
        let options = PdfOptions::default();
        let bytes = book
            .render_pdf_with_options(&options, PdfASettings::OFF)
            .unwrap();
        let objects = Objects::new(&bytes);
        let pages = objects.pages();
        assert_eq!(pages.len(), 2);
        let runs = painted_runs(&objects);
        let (_, headings) = outline(&objects);
        assert_eq!(
            headings
                .iter()
                .map(|h| h.title.as_str())
                .collect::<Vec<_>>(),
            ["One", "Two"]
        );
        let destinations = annotation_destinations(&objects);
        assert_eq!(destinations.len(), 2 + usize::from(with_navigation));
        let mut positions = Vec::new();
        for (index, (citation, note)) in [("FIRSTCITE", "FIRSTNOTE"), ("SECONDCITE", "SECONDNOTE")]
            .into_iter()
            .enumerate()
        {
            let citation = run_containing(&runs, citation);
            let note = run_containing(&runs, note);
            assert_eq!(note.page, pages[index], "chapter-local citation ownership");
            assert_eq!(citation.page, note.page);
            assert!(
                note.y < 200.0 && note.y < citation.y,
                "page-bottom placement"
            );
            assert!(note.size < citation.size, "footnote type size");
            assert!(
                destinations
                    .iter()
                    .any(|destination| destination.page == note.page
                        && destination.y >= note.y
                        && destination.y - note.y < 20.0),
                "citation still links to its own note"
            );
            positions.push((note.page, note.y, note.size));
        }
        if with_navigation {
            assert_eq!(
                link_at_run(&objects, run_containing(&runs, "Next")),
                headings[1].destination
            );
        }
        note_positions.push(positions);
        assert_eq!(
            bytes,
            book.render_pdf_with_options(&options, PdfASettings::OFF)
                .unwrap()
        );
    }
    assert_eq!(
        note_positions[0], note_positions[1],
        "adding a navigation link cannot switch citation layout"
    );
}

#[test]
fn book_note_headings_bind_by_source_when_physical_outline_order_interleaves() {
    let book = BookRenderer::new(&[
        BookInput {
            path: "one.md".into(),
            source: "# Repeat\n\nFIRSTCITE[^n].\n\n[Other](two.md#repeat) [Details](#noteheading)\n\n[^n]: ## Noteheading\n\n    FIRSTNOTE.\n".into(),
        },
        BookInput {
            path: "two.md".into(),
            source: "# Repeat\n\nSECONDCITE[^n].\n\n[Back](one.md#repeat) [Ownnote](#noteheading)\n\n[^n]: ## Noteheading\n\n    SECONDNOTE.\n".into(),
        },
    ]).unwrap();
    for toc in [false, true] {
        let options = PdfOptions {
            toc,
            ..PdfOptions::default()
        };
        for settings in [PdfASettings::OFF, PdfASettings::a2b_strict()] {
            let bytes = book.render_pdf_with_options(&options, settings).unwrap();
            let objects = Objects::new(&bytes);
            let pages = objects.pages();
            assert_eq!(pages.len(), 2);
            let (_, headings) = outline(&objects);
            assert_eq!(
                headings
                    .iter()
                    .map(|heading| heading.title.as_str())
                    .collect::<Vec<_>>(),
                ["Repeat", "Noteheading", "Repeat", "Noteheading"]
            );
            let runs = painted_runs(&objects);
            for (label, index) in [("Other", 2), ("Details", 1), ("Back", 0), ("Ownnote", 3)] {
                assert_eq!(
                    link_at_run(&objects, run_containing(&runs, label)),
                    headings[index].destination,
                    "{label}, toc={toc}"
                );
            }
            for (note, page) in [("FIRSTNOTE", pages[0]), ("SECONDNOTE", pages[1])] {
                let note = run_containing(&runs, note);
                assert_eq!(note.page, page);
                assert!(note.y < 200.0);
            }
            assert!(
                !bytes
                    .windows(b"fmd-book-pdf-nav/".len())
                    .any(|part| part == b"fmd-book-pdf-nav/")
            );
        }
    }
}

#[test]
fn book_heading_provenance_survives_alert_clones_in_body_and_page_notes() {
    let book = BookRenderer::new(&[
        BookInput {
            path: "one.md".into(),
            source: "# First\n\n> [!NOTE]\n> Context.\n>\n> ## Repeated\n>\n> Body section.\n\nFIRSTCITE[^n].\n\n[Bodylink](#repeated) [Notelink](#repeated-2) [Second](two.md#repeated)\n\n[^n]: > [!TIP]\n    > Foot context.\n    >\n    > ## Repeated\n    >\n    > FIRSTNOTE.\n".into(),
        },
        BookInput {
            path: "two.md".into(),
            source: "# Second\n\n- ## Repeated\n\n  List heading.\n\n[Firstbody](one.md#repeated) [Firstnote](one.md#repeated-2)\n".into(),
        },
    ]).unwrap();
    let options = PdfOptions::default();
    let bytes = book
        .render_pdf_with_options(&options, PdfASettings::OFF)
        .unwrap();
    let objects = Objects::new(&bytes);
    let (_, headings) = outline(&objects);
    assert_eq!(
        headings
            .iter()
            .map(|heading| heading.title.as_str())
            .collect::<Vec<_>>(),
        ["First", "Repeated", "Repeated", "Second", "Repeated"]
    );
    let runs = painted_runs(&objects);
    for (label, index) in [
        ("Bodylink", 1),
        ("Notelink", 2),
        ("Second", 4),
        ("Firstbody", 1),
        ("Firstnote", 2),
    ] {
        // A chapter heading also says Second; use the first chapter's link.
        let run = runs
            .iter()
            .find(|run| {
                run.text == label
                    && run.page
                        == if label.starts_with("First") {
                            objects.pages()[1]
                        } else {
                            objects.pages()[0]
                        }
            })
            .unwrap();
        assert_eq!(
            link_at_run(&objects, run),
            headings[index].destination,
            "{label}"
        );
    }
    assert!(run_containing(&runs, "FIRSTNOTE").y < 200.0);
}

#[test]
fn book_tall_note_fallback_keeps_heading_links_and_small_page_notes() {
    let tall = "Tall evidence remains visible.\n\n    ".repeat(45);
    let book = BookRenderer::new(&[
        BookInput {
            path: "one.md".into(),
            source: format!("# First\n\nSHORTCITE[^short] and LONGCITE[^long].\n\n[Smalltarget](#smallsection) [Talltarget](#tallsection) [Next](two.md#second)\n\n[^short]: ## Smallsection\n\n    SHORTNOTE.\n\n[^long]: ## Tallsection\n\n    {tall}LASTEVIDENCE.\n"),
        },
        BookInput {
            path: "two.md".into(),
            source: "# Second\n\n[Returnsmall](one.md#smallsection) [Returntall](one.md#tallsection)\n".into(),
        },
    ]).unwrap();
    let options = PdfOptions {
        optimal_pagination: true,
        ..PdfOptions::default()
    };
    let bytes = book
        .render_pdf_with_options(&options, PdfASettings::OFF)
        .unwrap();
    let objects = Objects::new(&bytes);
    let pages = objects.pages();
    assert!(pages.len() > 2);
    let (_, headings) = outline(&objects);
    let lookup = |title: &str| {
        headings
            .iter()
            .find(|heading| heading.title == title)
            .unwrap()
            .destination
    };
    assert!(headings.iter().any(|heading| heading.title == "Notes"));
    let runs = painted_runs(&objects);
    for (label, title) in [
        ("Smalltarget", "Smallsection"),
        ("Talltarget", "Tallsection"),
        ("Next", "Second"),
        ("Returnsmall", "Smallsection"),
        ("Returntall", "Tallsection"),
    ] {
        assert_eq!(
            link_at_run(&objects, run_containing(&runs, label)),
            lookup(title),
            "{label}"
        );
    }
    let small = run_containing(&runs, "SHORTNOTE");
    assert_eq!(small.page, pages[0]);
    assert!(small.y < 200.0);
    let last = run_containing(&runs, "LASTEVIDENCE");
    assert_ne!(last.page, pages[0]);
    let destinations = annotation_destinations(&objects);
    assert!(
        destinations
            .iter()
            .any(|target| target.page == small.page && target.y < 200.0)
    );
    assert!(
        destinations
            .iter()
            .any(|target| target.page == lookup("Tallsection").page
                && target.y >= lookup("Tallsection").y)
    );
}

#[test]
fn books_without_local_links_preserve_ordinary_body_paint_and_note_policy() {
    let book = BookRenderer::new(&[
        BookInput {
            path: "one.md".into(),
            source: "# First\n\n> [!TIP]\n> Context.\n>\n> ## Nested\n>\n> Detail.\n\nSource[^n].\n\n[^n]: ## Evidence\n\n    Citation.\n".into(),
        },
        BookInput {
            path: "two.md".into(),
            source: "# Second\n\n[External](https://example.org) and claim[^n].\n\n[^n]: Other citation.\n".into(),
        },
    ]).unwrap();
    let document = franken_markdown::book::book_pdf_document(book.book());
    for toc in [false, true] {
        let options = PdfOptions {
            toc,
            ..PdfOptions::default()
        };
        let bytes = book
            .render_pdf_with_options(&options, PdfASettings::OFF)
            .unwrap();
        let standalone = render_pdf_document(&document, &options).unwrap();
        assert_eq!(
            pdf_content::page_content_streams(&bytes),
            pdf_content::page_content_streams(&standalone)
        );
        assert_tree(
            &Objects::new(&bytes),
            &["First", "Nested", "Evidence", "Second"],
            &[None, Some(0), Some(0), None],
            &[2, 0, 0, 0],
        );
        assert_eq!(
            standalone,
            render_pdf_document_emitted(&document, &options, PdfEmitOptions::monolithic()).unwrap()
        );
        assert_eq!(
            bytes,
            book.render_pdf_with_options(&options, PdfASettings::OFF)
                .unwrap()
        );
    }
}

#[test]
fn book_chapter_break_precedes_the_whole_leading_list_or_alert() {
    for (source, labels) in [
        (
            "- CHAPTERTWO\n\n  > QUOTEDBODY\n",
            ["CHAPTERTWO", "QUOTEDBODY"],
        ),
        ("> [!NOTE]\n> CHAPTERTWO\n", ["Note", "CHAPTERTWO"]),
    ] {
        let book = BookRenderer::new(&[
            BookInput {
                path: "one.md".into(),
                source: "CHAPTERONE\n".into(),
            },
            BookInput {
                path: "two.md".into(),
                source: source.into(),
            },
        ])
        .unwrap();
        let document = franken_markdown::book::book_pdf_document(book.book());
        for (optimal_pagination, strict_pagination) in [(false, false), (true, false), (true, true)]
        {
            let options = PdfOptions {
                optimal_pagination,
                strict_pagination,
                page_numbers: false,
                ..PdfOptions::default()
            };
            let pdf = render_pdf_document(&document, &options).unwrap();
            let objects = Objects::new(&pdf);
            let pages = objects.pages();
            assert_eq!(pages.len(), 2);
            let runs = painted_runs(&objects);
            assert_eq!(run_containing(&runs, "CHAPTERONE").page, pages[0]);
            for label in labels {
                assert_eq!(
                    run_containing(&runs, label).page,
                    pages[1],
                    "the complete chapter opening must follow its boundary: {label}, optimal={optimal_pagination}, strict={strict_pagination}"
                );
            }
            let book_pdf = book
                .render_pdf_with_options(&options, PdfASettings::OFF)
                .unwrap();
            assert_eq!(
                pdf_content::page_content_streams(&pdf),
                pdf_content::page_content_streams(&book_pdf)
            );
            let chapter_bookmarks = assert_tree(
                &Objects::new(&book_pdf),
                &["one", "two"],
                &[None, None],
                &[0, 0],
            );
            assert_eq!(chapter_bookmarks[0].destination.page, pages[0]);
            assert_eq!(chapter_bookmarks[1].destination.page, pages[1]);
            assert_eq!(
                pdf,
                render_pdf_document_emitted(&document, &options, PdfEmitOptions::monolithic())
                    .unwrap(),
            );
        }
    }
}

fn assert_forced_page_map(
    document: &franken_markdown::Document,
    expected: &[&[&str]],
    narrow: bool,
) {
    for (optimal_pagination, strict_pagination) in [(false, false), (true, false), (true, true)] {
        let mut options = PdfOptions {
            optimal_pagination,
            strict_pagination,
            page_numbers: false,
            ..PdfOptions::default()
        };
        if narrow {
            options.theme.page.size.width_pt = 144.0;
            options.theme.page.margins.left_pt = 36.0;
            options.theme.page.margins.right_pt = 36.0;
        }
        let pdf = render_pdf_document(document, &options).unwrap();
        let objects = Objects::new(&pdf);
        let pages = objects.pages();
        assert_eq!(pages.len(), expected.len());
        let runs = painted_runs(&objects);
        let mut previous = None;
        for (page, labels) in expected.iter().enumerate() {
            for label in *labels {
                let matching: Vec<_> = runs
                    .iter()
                    .enumerate()
                    .filter(|(_, run)| run.text.contains(*label))
                    .collect();
                assert_eq!(matching.len(), 1, "{label} must occur exactly once");
                let (position, run) = matching[0];
                assert_eq!(
                    run.page, pages[page],
                    "{label}: optimal={optimal_pagination}, strict={strict_pagination}, narrow={narrow}"
                );
                if let Some(previous) = previous {
                    assert!(position > previous, "{label} must retain source order");
                }
                previous = Some(position);
            }
        }
        if narrow {
            for (index, page) in pages.iter().enumerate() {
                let marker: String = runs
                    .iter()
                    .filter(|run| run.page == *page)
                    .filter(|run| run.text.chars().all(|ch| ch.is_ascii_digit() || ch == '.'))
                    .map(|run| run.text.as_str())
                    .collect();
                assert_eq!(marker, format!("{}.", u128::from(u64::MAX) + index as u128));
            }
        }
        assert_eq!(
            pdf,
            render_pdf_document_emitted(document, &options, PdfEmitOptions::monolithic()).unwrap(),
        );
    }
}

#[test]
fn inner_and_trailing_quote_breaks_keep_their_forward_source_boundary() {
    let mut middle = parse_markdown("BEFORE\n\n> QUOTEONE\n>\n> QUOTETWO\n\nAFTER\n");
    let Block::BlockQuote(inner) = &mut middle.blocks[1] else {
        panic!("fixture must contain a quote");
    };
    inner.insert(1, Block::PageBreak);
    assert_forced_page_map(
        &middle,
        &[&["BEFORE", "QUOTEONE"], &["QUOTETWO", "AFTER"]],
        false,
    );

    let mut trailing = parse_markdown("BEFORE\n\n> QUOTED\n\nAFTER\n");
    let Block::BlockQuote(inner) = &mut trailing.blocks[1] else {
        panic!("fixture must contain a quote");
    };
    inner.push(Block::PageBreak);
    assert_forced_page_map(&trailing, &[&["BEFORE", "QUOTED"], &["AFTER"]], false);
    // An incoming chapter boundary and an outgoing child boundary are
    // separate events. Finishing the outer quote must retain both.
    trailing.blocks.insert(1, Block::PageBreak);
    assert_forced_page_map(&trailing, &[&["BEFORE"], &["QUOTED"], &["AFTER"]], false);
}

#[test]
fn list_item_breaks_reach_the_next_body_or_item_in_both_marker_geometries() {
    let mut within = parse_markdown("BEFORE\n\n- LISTONE\n\n  LISTTWO\n\n  > QUOTED\n\nAFTER\n");
    let Block::List(list) = &mut within.blocks[1] else {
        panic!("fixture must contain a list");
    };
    list.items[0].blocks.insert(1, Block::PageBreak);
    let expected: &[&[&str]] = &[&["BEFORE", "LISTONE"], &["LISTTWO", "QUOTED", "AFTER"]];
    assert_forced_page_map(&within, expected, false);

    let mut between = parse_markdown("BEFORE\n\n- LISTONE\n\n- LISTTWO\n\n  > QUOTED\n\nAFTER\n");
    let Block::List(list) = &mut between.blocks[1] else {
        panic!("fixture must contain a list");
    };
    list.items[0].blocks.push(Block::PageBreak);
    assert_forced_page_map(&between, expected, false);

    // A long ordered marker cannot leave a hanging text measure on a narrow
    // page. Its separate marker rows must travel with the next item's body.
    let Block::List(list) = &mut between.blocks[1] else {
        unreachable!();
    };
    list.ordered = true;
    list.start = u64::MAX;
    assert_forced_page_map(&between, expected, true);

    let nested = franken_markdown::Document {
        blocks: vec![
            within.blocks[0].clone(),
            Block::BlockQuote(vec![within.blocks[1].clone()]),
            within.blocks[2].clone(),
        ],
    };
    assert_forced_page_map(&nested, expected, false);
}

#[test]
fn empty_containers_and_repeated_forced_breaks_do_not_create_blank_pages() {
    let paragraphs = parse_markdown("FIRST\n\nSECOND\n").blocks;
    let empty = Block::BlockQuote(Vec::new());
    let document = franken_markdown::Document {
        blocks: vec![
            Block::PageBreak,
            Block::BlockQuote(vec![Block::PageBreak]),
            empty.clone(),
            paragraphs[0].clone(),
            Block::PageBreak,
            empty.clone(),
            Block::List(franken_markdown::List {
                ordered: false,
                start: 1,
                tight: true,
                items: Vec::new(),
            }),
            Block::PageBreak,
            paragraphs[1].clone(),
            Block::BlockQuote(vec![Block::PageBreak]),
            Block::PageBreak,
        ],
    };
    assert_forced_page_map(&document, &[&["FIRST"], &["SECOND"]], false);

    let only_boundaries = franken_markdown::Document {
        blocks: vec![Block::PageBreak, empty, Block::PageBreak],
    };
    let options = PdfOptions::default();
    assert_eq!(
        render_pdf_document(&only_boundaries, &options).unwrap(),
        render_pdf_document(&franken_markdown::Document::default(), &options).unwrap(),
    );
}
