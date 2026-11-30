//! Baseline-grid acceptance reads the PDF's own pages, text matrices and fonts.
//! No layout, pagination or verification-text-layer helper supplies the oracle.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use std::collections::{BTreeMap, BTreeSet};

use franken_markdown::{
    BaselineGrid, PageMargins, PdfEmitOptions, PdfImageAsset, PdfOptions, parse_markdown,
    render_pdf, render_pdf_document_emitted,
};

const PRECISION: f64 = 0.015;

struct Objects<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    xref: usize,
}

impl<'a> Objects<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let marker = b"startxref\n";
        let start = bytes
            .windows(marker.len())
            .rposition(|x| x == marker)
            .unwrap();
        let xref = std::str::from_utf8(&bytes[start + marker.len()..])
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut lines = std::str::from_utf8(&bytes[xref..]).unwrap().lines();
        assert_eq!(lines.next(), Some("xref"));
        let section: Vec<_> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(
            section[0], "0",
            "the writer emits one complete xref subsection"
        );
        let count: usize = section[1].parse().unwrap();
        let offsets = lines
            .take(count)
            .map(|line| {
                let parts: Vec<_> = line.split_whitespace().collect();
                if parts[2] == "n" {
                    parts[0].parse().unwrap()
                } else {
                    0
                }
            })
            .collect();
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
            .filter(|&offset| offset > start)
            .min()
            .unwrap_or(self.xref);
        let header = format!("{id} 0 obj\n");
        let object = &self.bytes[start..end];
        assert!(
            object.starts_with(header.as_bytes()),
            "xref must identify the actual object"
        );
        &object[header.len()..]
    }

    fn dictionary(&self, id: usize) -> &'a str {
        let body = self.body(id);
        let end = body
            .windows(8)
            .position(|part| part == b"\nstream\n")
            .unwrap_or(body.len());
        std::str::from_utf8(&body[..end]).unwrap()
    }

    fn stream(&self, id: usize) -> String {
        let body = self.body(id);
        let start = body
            .windows(8)
            .position(|part| part == b"\nstream\n")
            .unwrap();
        let dictionary = std::str::from_utf8(&body[..start]).unwrap();
        let length = number_after(dictionary, "/Length ") as usize;
        let payload = &body[start + 8..start + 8 + length];
        let bytes = if dictionary.contains("/FlateDecode") {
            franken_markdown::zlib_decompress(payload, 1 << 24).unwrap()
        } else {
            assert!(
                !dictionary.contains("/Filter"),
                "unsupported test stream filter"
            );
            payload.to_vec()
        };
        String::from_utf8(bytes).unwrap()
    }
}

fn number_after(dictionary: &str, key: &str) -> f64 {
    dictionary
        .split_once(key)
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .trim_end_matches(']')
        .parse()
        .unwrap()
}

fn reference_after(dictionary: &str, key: &str) -> usize {
    number_after(dictionary, key) as usize
}

#[derive(Debug, Clone)]
struct FontMap {
    unicode: BTreeMap<u16, String>,
    cap_height: f64,
    descent: f64,
}

fn font_map(objects: &Objects<'_>, id: usize) -> FontMap {
    let font = objects.dictionary(id);
    let cmap = objects.stream(reference_after(font, "/ToUnicode "));
    let mut unicode = BTreeMap::new();
    let mut in_char_map = false;
    for line in cmap.lines() {
        if line.ends_with(" beginbfchar") {
            in_char_map = true;
            continue;
        }
        if line == "endbfchar" {
            in_char_map = false;
            continue;
        }
        if !in_char_map {
            continue;
        }
        let entries: Vec<_> = line.split_whitespace().collect();
        let id = u16::from_str_radix(entries[0].trim_matches(['<', '>']), 16).unwrap();
        let encoded = entries[1].trim_matches(['<', '>']);
        let units: Vec<u16> = encoded
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
            .collect();
        unicode.insert(id, String::from_utf16(&units).unwrap());
    }
    assert!(
        !unicode.is_empty(),
        "font must expose selectable painted glyphs"
    );
    let descendant = objects.dictionary(reference_after(font, "/DescendantFonts ["));
    let descriptor = objects.dictionary(reference_after(descendant, "/FontDescriptor "));
    FontMap {
        unicode,
        cap_height: number_after(descriptor, "/CapHeight ") / 1000.0,
        descent: number_after(descriptor, "/Descent ") / 1000.0,
    }
}

#[derive(Debug, Clone)]
struct PaintedRun {
    x: f64,
    y: f64,
    size: f64,
    cap_height: f64,
    descent: f64,
    text: String,
    artifact: bool,
}

#[derive(Debug, Clone)]
struct PaintedPage {
    width: f64,
    height: f64,
    runs: Vec<PaintedRun>,
    content: String,
}

fn decode_painted_runs(content: &str, fonts: &BTreeMap<&str, FontMap>) -> Vec<PaintedRun> {
    let mut runs = Vec::new();
    let mut artifacts = Vec::new();
    let mut font = None;
    let mut size = 0.0;
    let mut x = 0.0;
    let mut y = 0.0;
    let mut render_mode = 0;
    let mut in_text = false;
    let mut pending: Option<PaintedRun> = None;
    for operation in pdf_content::operations(content) {
        match operation.operator {
            "BDC" | "BMC" => artifacts.push(
                operation.operands[0] == "/Artifact" || artifacts.last().copied().unwrap_or(false),
            ),
            "EMC" => {
                artifacts.pop().expect("balanced marked content");
            }
            "BT" => {
                assert!(!in_text);
                in_text = true;
            }
            "ET" | "Tf" | "Tm" | "Tr" => {
                if let Some(run) = pending.take() {
                    runs.push(run);
                }
                match operation.operator {
                    "ET" => {
                        assert!(in_text);
                        in_text = false;
                    }
                    "Tf" => {
                        font = Some(&fonts[operation.operands[0]]);
                        size = operation.operands[1].parse().unwrap();
                    }
                    "Tr" => render_mode = operation.operands[0].parse::<u8>().unwrap(),
                    "Tm" => {
                        let matrix = operation
                            .operands
                            .iter()
                            .map(|value| value.parse::<f64>().unwrap())
                            .collect::<Vec<_>>();
                        assert_eq!(
                            &matrix[..4],
                            &[1.0, 0.0, 0.0, 1.0],
                            "fixture text is untransformed"
                        );
                        x = matrix[4];
                        y = matrix[5];
                    }
                    _ => unreachable!(),
                }
            }
            "Td" | "TD" | "T*" => {
                panic!("extend the decoder before accepting relative text motion")
            }
            "TJ" | "Tj" => {
                assert!(in_text);
                let ids = pdf_content::glyph_ids(&operation);
                if render_mode == 3 || ids.is_empty() {
                    continue;
                }
                let face = font.expect("glyph painting needs an active font");
                let artifact = artifacts.last().copied().unwrap_or(false);
                if pending.as_ref().is_some_and(|run| run.artifact != artifact)
                    && let Some(run) = pending.take()
                {
                    runs.push(run);
                }
                let run = pending.get_or_insert_with(|| PaintedRun {
                    x,
                    y,
                    size,
                    cap_height: face.cap_height,
                    descent: face.descent,
                    text: String::new(),
                    artifact,
                });
                for id in ids {
                    run.text.push_str(
                        face.unicode
                            .get(&id)
                            .expect("painted glyph must have a ToUnicode mapping"),
                    );
                }
            }
            _ => {}
        }
    }
    assert!(artifacts.is_empty(), "balanced marked-content stack");
    assert!(!in_text && pending.is_none(), "balanced text objects");
    runs
}

fn painted_pages(pdf: &[u8]) -> Vec<PaintedPage> {
    let objects = Objects::new(pdf);
    let pages = (1..objects.offsets.len())
        .find(|&id| objects.dictionary(id).contains("/Type /Pages "))
        .unwrap();
    let kids = objects
        .dictionary(pages)
        .split_once("/Kids [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .collect::<Vec<_>>();
    assert_eq!(kids.len() % 3, 0);
    kids.as_chunks::<3>()
        .0
        .iter()
        .map(|reference| {
            let dictionary = objects.dictionary(reference[0].parse().unwrap());
            let media: Vec<f64> = dictionary
                .split_once("/MediaBox [")
                .unwrap()
                .1
                .split_once(']')
                .unwrap()
                .0
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            assert_eq!(&media[..2], &[0.0, 0.0]);
            let resources = dictionary
                .split_once("/Font <<")
                .unwrap()
                .1
                .split_once(">>")
                .unwrap()
                .0;
            let resources: Vec<_> = resources.split_whitespace().collect();
            assert_eq!(resources.len() % 4, 0);
            let fonts: BTreeMap<&str, FontMap> = resources
                .as_chunks::<4>()
                .0
                .iter()
                .map(|entry| (entry[0], font_map(&objects, entry[1].parse().unwrap())))
                .collect();
            let content = objects.stream(reference_after(dictionary, "/Contents "));
            let runs = decode_painted_runs(&content, &fonts);
            PaintedPage {
                width: media[2],
                height: media[3],
                runs,
                content,
            }
        })
        .collect()
}

fn is_body_baseline(run: &PaintedRun) -> bool {
    !run.artifact
        && run
            .text
            .chars()
            .any(|character| character.is_ascii_alphabetic())
}

fn check_grid(pages: &[PaintedPage], opts: &PdfOptions, pitch: f64) -> Result<(), String> {
    let margins = opts.theme.page.margins;
    for (page_index, page) in pages.iter().enumerate() {
        let origin = page.height - f64::from(margins.top_pt);
        for run in page.runs.iter().filter(|run| is_body_baseline(run)) {
            let steps = (origin - run.y) / pitch;
            let distance = ((steps - steps.round()) * pitch).abs();
            if distance > PRECISION {
                return Err(format!(
                    "page {} {:?}: y={} is {}pt off grid",
                    page_index + 1,
                    run.text,
                    run.y,
                    distance
                ));
            }
            let top = run.y + run.cap_height * run.size;
            let bottom = run.y + run.descent * run.size;
            if top > origin + 0.025 || bottom < f64::from(margins.bottom_pt) - 0.025 {
                return Err(format!(
                    "page {} {:?}: font ink bounds {bottom}..{top} leave body {}..{origin}",
                    page_index + 1,
                    run.text,
                    margins.bottom_pt
                ));
            }
            if run.x < f64::from(margins.left_pt) - 0.025
                || run.x > page.width - f64::from(margins.right_pt) + 0.025
            {
                return Err(format!(
                    "page {} {:?}: x={} leaves horizontal body bounds",
                    page_index + 1,
                    run.text,
                    run.x
                ));
            }
        }
    }
    Ok(())
}

fn check_separate_rows(pages: &[PaintedPage]) -> Result<(), String> {
    for (page_index, page) in pages.iter().enumerate() {
        let mut rows: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
        for run in page.runs.iter().filter(|run| is_body_baseline(run)) {
            let key = (run.y * 100.0).round() as i64;
            let row = rows
                .entry(key)
                .or_insert((f64::INFINITY, f64::NEG_INFINITY));
            row.0 = row.0.min(run.y + run.descent * run.size);
            row.1 = row.1.max(run.y + run.cap_height * run.size);
        }
        let rows: Vec<_> = rows.values().collect();
        for pair in rows.windows(2) {
            if pair[0].1 > pair[1].0 + 0.025 {
                return Err(format!(
                    "page {} distinct rows overlap: {:?}, {:?}",
                    page_index + 1,
                    pair[0],
                    pair[1]
                ));
            }
        }
    }
    Ok(())
}

fn body_text(pages: &[PaintedPage]) -> String {
    pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|run| !run.artifact)
        .flat_map(|run| run.text.chars())
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn crowded_grid_notes(count: usize, rows: usize) -> String {
    let mut source = String::from("# Heading\n\nPreface.\n\nCLAIM");
    for note in 0..count {
        source.push_str(&format!("[^n{note}]"));
    }
    source.push_str("\n\n");
    for note in 0..count {
        source.push_str(&format!("[^n{note}]: NOTE{note}LINE0  \n"));
        for row in 1..rows {
            source.push_str(&format!("    NOTE{note}LINE{row}"));
            source.push_str(if row + 1 == rows { "\n" } else { "  \n" });
        }
        source.push('\n');
    }
    source
}

/// Resolve real annotation destinations through the emitted page tree. This
/// checks that changing a page note into an endnote moves its citation target
/// with the painted numbered paragraph instead of leaving a stale location.
fn note_destinations(pdf: &[u8]) -> Vec<(usize, f64)> {
    let objects = Objects::new(pdf);
    let pages_id = (1..objects.offsets.len())
        .find(|&id| objects.dictionary(id).contains("/Type /Pages "))
        .unwrap();
    let children: Vec<_> = objects
        .dictionary(pages_id)
        .split_once("/Kids [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .collect();
    let pages: BTreeMap<usize, usize> = children
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .map(|(index, child)| (child[0].parse().unwrap(), index))
        .collect();
    (1..objects.offsets.len())
        .filter_map(|id| {
            let object = objects.dictionary(id);
            if !object.contains("/Subtype /Link") {
                return None;
            }
            let destination: Vec<_> = object
                .split_once("/Dest [")?
                .1
                .split_once(']')?
                .0
                .split_whitespace()
                .collect();
            assert_eq!(destination[3], "/XYZ");
            Some((
                pages[&destination[0].parse().unwrap()],
                destination[5].parse().unwrap(),
            ))
        })
        .collect()
}

#[test]
fn final_grid_context_admits_only_page_notes_that_really_fit() {
    for strict in [false, true] {
        for pitch in [13.0, 13.125] {
            for small_page in [false, true] {
                let (notes, rows) = if small_page { (3, 2) } else { (4, 6) };
                let source = crowded_grid_notes(notes, rows);
                let mut opts = PdfOptions {
                    strict_pagination: strict,
                    metadata_epoch_seconds: Some(1_700_000_000),
                    ..PdfOptions::default()
                };
                opts.theme.page.baseline_grid = Some(BaselineGrid::from_points(pitch).unwrap());
                if small_page {
                    opts.theme.page.size.width_pt = 300.0;
                    opts.theme.page.size.height_pt = 240.0;
                    opts.theme.page.margins = PageMargins {
                        top_pt: 24.0,
                        right_pt: 24.0,
                        bottom_pt: 24.0,
                        left_pt: 24.0,
                    };
                }
                let rendered = franken_markdown::render_pdf_reported(&source, &opts).unwrap();
                if strict {
                    assert!(rendered.pagination.page_breaks.is_exact());
                }
                let pages = painted_pages(&rendered.bytes);
                check_grid(&pages, &opts, pitch).unwrap();
                check_separate_rows(&pages).unwrap();
                let text = body_text(&pages);
                assert_eq!(text.matches("Notes").count(), 1);
                let destinations = note_destinations(&rendered.bytes);
                assert_eq!(destinations.len(), notes);
                for note in 0..notes {
                    let mut previous = 0;
                    for row in 0..rows {
                        let token = format!("NOTE{note}LINE{row}");
                        assert_eq!(text.matches(&token).count(), 1, "{token}");
                        let position = text.find(&token).unwrap();
                        assert!(position >= previous);
                        previous = position;
                    }
                    let token = format!("NOTE{note}LINE0");
                    let (page_index, run) = pages
                        .iter()
                        .enumerate()
                        .find_map(|(index, page)| {
                            page.runs
                                .iter()
                                .find(|run| run.text.contains(&token))
                                .map(|run| (index, run))
                        })
                        .unwrap();
                    assert!(
                        destinations.iter().any(|&(page, y)| {
                            page == page_index && (y - (run.y + run.size * 0.9)).abs() < 0.025
                        }),
                        "citation must target the painted {token}"
                    );
                    if note == 0 {
                        assert_eq!(run.size, 9.35, "eligible notes retain footnote type");
                    }
                    if note + 1 == notes {
                        assert_eq!(run.size, 11.0, "excess notes use complete endnote layout");
                    }
                }
                // The generated Notes heading is an ordinary outline entry,
                // as in preexisting endnote output. Individual numbered note
                // destinations must not introduce additional bookmarks.
                let objects = Objects::new(&rendered.bytes);
                let titles: Vec<_> = (1..objects.offsets.len())
                    .filter_map(|id| {
                        let object = objects.dictionary(id);
                        if !object.contains("/Parent ") {
                            return None;
                        }
                        object
                            .split_once("/Title (")
                            .map(|(_, rest)| rest.split_once(')').unwrap().0.to_string())
                    })
                    .collect();
                assert_eq!(titles, ["Heading", "Notes"]);
            }
        }
    }
}

#[test]
fn grid_note_admission_includes_full_size_rich_endnotes_in_its_context() {
    let source = r"CLAIM[^a][^b][^c]

[^a]: NOTEAONE\
    NOTEATWO

[^b]: NOTEBONE\
    NOTEBTWO

[^c]: # RichHeading

    RICHPARA

    - LISTONE
    - LISTTWO

    ```text
    CODEONE
    CODETWO
    ```

    | HEADCOL |
    | --- |
    | CELLONE |

    TAILEND
";
    let mut opts = options(13.0);
    opts.theme.page.size.width_pt = 300.0;
    opts.theme.page.size.height_pt = 240.0;
    opts.theme.page.margins = PageMargins {
        top_pt: 24.0,
        right_pt: 24.0,
        bottom_pt: 24.0,
        left_pt: 24.0,
    };
    for strict in [false, true] {
        opts.strict_pagination = strict;
        let rendered = franken_markdown::render_pdf_reported(source, &opts).unwrap();
        if strict {
            assert!(rendered.pagination.page_breaks.is_exact());
        }
        let pages = painted_pages(&rendered.bytes);
        check_grid(&pages, &opts, 13.0).unwrap();
        check_separate_rows(&pages).unwrap();
        let text = body_text(&pages);
        let mut previous = 0;
        for token in [
            "RichHeading",
            "RICHPARA",
            "LISTONE",
            "LISTTWO",
            "CODEONE",
            "CODETWO",
            "HEADCOL",
            "CELLONE",
            "TAILEND",
        ] {
            assert_eq!(text.matches(token).count(), 1, "{token}");
            let position = text.find(token).unwrap();
            assert!(position >= previous, "rich note content order: {token}");
            previous = position;
        }
        for token in ["NOTEAONE", "NOTEATWO", "NOTEBONE", "NOTEBTWO"] {
            assert_eq!(text.matches(token).count(), 1, "{token}");
        }
        let raw = String::from_utf8_lossy(&rendered.bytes);
        for tag in ["/S /Table", "/S /Code", "/S /L "] {
            assert!(raw.contains(tag), "rich note retains {tag}");
        }
        assert_eq!(note_destinations(&rendered.bytes).len(), 3);
    }
}

#[test]
fn endnote_heading_spacing_is_rounded_once_from_the_natural_body_gap() {
    let mut opts = PdfOptions {
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    opts.theme.page.baseline_grid = Some(BaselineGrid::from_points(13.0).unwrap());
    let bytes = render_pdf("CLAIM\n\n[^orphan]: ENDNOTE", &opts).unwrap();
    let pages = painted_pages(&bytes);
    check_grid(&pages, &opts, 13.0).unwrap();
    check_separate_rows(&pages).unwrap();
    let claim = pages[0]
        .runs
        .iter()
        .find(|run| run.text == "CLAIM")
        .unwrap();
    let heading = pages[0]
        .runs
        .iter()
        .find(|run| run.text == "Notes")
        .unwrap();
    // The natural paragraph gap (7pt) and Notes spacing (19pt) total two
    // 13pt pitches, followed by the heading's two-pitch leading. Rounding
    // the paragraph gap before adding Notes spacing would add a fifth pitch.
    assert!((claim.y - heading.y - 52.0).abs() < 0.025);
    assert_eq!(body_text(&pages).matches("ENDNOTE").count(), 1);
}

#[test]
fn shared_grid_note_admission_preserves_emitter_and_browser_parity() {
    let source = crowded_grid_notes(4, 6);
    let mut opts = PdfOptions {
        strict_pagination: true,
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    opts.theme.page.baseline_grid = Some(BaselineGrid::from_points(13.0).unwrap());
    let doc = parse_markdown(&source);
    let expected = render_pdf(&source, &opts).unwrap();
    for emission in [
        franken_markdown::PdfPageEmission::Monolithic,
        franken_markdown::PdfPageEmission::Chunked,
    ] {
        assert_eq!(
            expected,
            render_pdf_document_emitted(
                &doc,
                &opts,
                PdfEmitOptions {
                    emission,
                    ..PdfEmitOptions::default()
                }
            )
            .unwrap()
        );
    }
    let browser = franken_markdown::wasm::render_pdf(
        &source,
        &franken_markdown::wasm::WasmRenderOptions {
            theme: opts.theme.clone(),
            strict_pagination: true,
            metadata_epoch_seconds: opts.metadata_epoch_seconds,
            ..franken_markdown::wasm::WasmRenderOptions::default()
        },
    )
    .unwrap();
    assert_eq!(expected, browser.bytes);
    assert!(browser.diagnostics.is_empty(), "{:?}", browser.diagnostics);
}

#[test]
fn crowded_notes_without_a_grid_keep_their_pre_fix_pdf_bytes() {
    // Captured from the preserved 8b0d88d executable before this fix, using
    // the exact source above and SOURCE_DATE_EPOCH=1700000000.
    let opts = PdfOptions {
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    let source = crowded_grid_notes(4, 6);
    let mut prepared = parse_markdown(&source);
    // Independently prepare this fixed four-note fixture. The compatibility
    // API still pins the original bytes; source publication adds typed roles.
    let numerals = ["¹", "²", "³", "⁴"];
    for block in &mut prepared.blocks {
        match block {
            franken_markdown::Block::Paragraph(inlines) => {
                for inline in inlines {
                    if let franken_markdown::Inline::FootnoteRef { id } = inline {
                        let number = id.strip_prefix('n').unwrap().parse::<usize>().unwrap();
                        *inline = franken_markdown::Inline::Link {
                            dest: format!("#fmd-fn-{}", number + 1),
                            title: None,
                            content: vec![franken_markdown::Inline::Text(numerals[number].into())],
                        };
                    }
                }
            }
            franken_markdown::Block::FootnoteDefinition { id, blocks } => {
                let number = id.strip_prefix('n').unwrap().parse::<usize>().unwrap();
                *id = format!("fmd-fn-{}", number + 1);
                let franken_markdown::Block::Paragraph(inlines) = &mut blocks[0] else {
                    panic!("fixture starts with prose");
                };
                inlines.insert(
                    0,
                    franken_markdown::Inline::Text(format!("{} ", numerals[number])),
                );
            }
            _ => {}
        }
    }
    let bytes =
        franken_markdown::pdf::render(&prepared, &opts, franken_markdown::PdfASettings::OFF)
            .unwrap();
    let actual = render_pdf(&source, &opts).unwrap();
    pdf_content::assert_same_paint(&actual, &bytes);
    let structure = String::from_utf8_lossy(&actual);
    assert_eq!(structure.matches("/S /Note ").count(), 4);
    assert_eq!(structure.matches("/S /Reference ").count(), 4);
    let fingerprint = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    assert_eq!((bytes.len(), fingerprint), (14_465, 0x6568_0eff_bcd4_0abb));
}

fn options(pitch: f32) -> PdfOptions {
    let mut options = PdfOptions {
        page_numbers: false,
        metadata_epoch_seconds: Some(1_700_000_000),
        ..PdfOptions::default()
    };
    options.theme.page.baseline_grid = Some(BaselineGrid::from_points(f64::from(pitch)).unwrap());
    options.theme.page.size.width_pt = 360.0;
    options.theme.page.size.height_pt = 300.0;
    options.theme.page.margins = PageMargins {
        top_pt: 37.25,
        right_pt: 28.5,
        bottom_pt: 29.75,
        left_pt: 41.125,
    };
    options
}

/// Read the painted checkbox paths, including the border's actual line width.
/// Their accessible `[ ]`/`[x]` text is invisible and has different ink bounds.
fn painted_checkboxes(content: &str) -> Vec<(f64, f64)> {
    content
        .lines()
        .filter(|line| {
            line.starts_with("q ")
                && (line.contains("0.506 0.549 0.596 RG") || line.contains("f 1 1 1 RG"))
        })
        .map(|line| {
            let mut stroke = 1.0;
            let mut path = (f64::INFINITY, f64::NEG_INFINITY);
            let mut ink = path;
            for operation in pdf_content::operations(line) {
                match operation.operator {
                    "w" => stroke = operation.operands[0].parse::<f64>().unwrap(),
                    "m" | "l" | "c" => {
                        for xy in operation.operands.as_chunks::<2>().0 {
                            let y = xy[1].parse::<f64>().unwrap();
                            path.0 = path.0.min(y);
                            path.1 = path.1.max(y);
                        }
                    }
                    "f" | "S" => {
                        let border = if operation.operator == "S" {
                            stroke / 2.0
                        } else {
                            0.0
                        };
                        ink.0 = ink.0.min(path.0 - border);
                        ink.1 = ink.1.max(path.1 + border);
                        path = (f64::INFINITY, f64::NEG_INFINITY);
                    }
                    _ => {}
                }
            }
            assert!(
                ink.0.is_finite() && ink.1 > ink.0,
                "painted checkbox: {line}"
            );
            ink
        })
        .collect()
}

#[test]
fn compact_task_lists_keep_their_painted_checkboxes_inside_grid_rows() {
    for checked in [false, true] {
        let mark = if checked { "x" } else { " " };
        let source = format!("- [{mark}] TASK\n").repeat(48);
        let mut opts = options(1.01);
        opts.base_font_size = Some(6.0);
        opts.use_theme_spacing = true;
        opts.theme.spacing.line_height = 1.0;
        let pages = painted_pages(&render_pdf(&source, &opts).unwrap());
        assert!(pages.len() > 1, "checkboxes exercise physical page breaks");
        check_grid(&pages, &opts, 1.01).unwrap();
        let mut count = 0;
        for page in &pages {
            let top = page.height - f64::from(opts.theme.page.margins.top_pt);
            let bottom = f64::from(opts.theme.page.margins.bottom_pt);
            let mut preceding_bottom = top;
            for (lower, upper) in painted_checkboxes(&page.content) {
                assert!(
                    upper <= top + PRECISION,
                    "checkbox leaves top: {upper} > {top}"
                );
                assert!(
                    lower >= bottom - PRECISION,
                    "checkbox leaves bottom: {lower} < {bottom}"
                );
                assert!(
                    upper <= preceding_bottom + PRECISION,
                    "checkboxes overlap: {upper} > {preceding_bottom}"
                );
                preceding_bottom = lower;
                count += 1;
            }
        }
        assert_eq!(count, 48);
        assert_eq!(body_text(&pages).matches("TASK").count(), 48);
        assert!(
            pages
                .iter()
                .flat_map(|page| &page.runs)
                .filter(|run| run.text.contains("TASK"))
                .all(|run| run.size == 6.0)
        );
    }
}

#[test]
fn disabled_grid_preserves_preexisting_pdf_bytes() {
    // Recorded before baseline-grid implementation, from the exact-source PDF
    // acceptance fixture at a341e9c. This test cannot regenerate its expectation.
    let mut opts = PdfOptions {
        optimal_pagination: true,
        ..PdfOptions::default()
    };
    opts.theme.page.size.width_pt = 400.0;
    opts.theme.page.size.height_pt = 172.0;
    opts.theme.page.margins = PageMargins {
        top_pt: 36.0,
        right_pt: 36.0,
        bottom_pt: 36.0,
        left_pt: 36.0,
    };
    assert!(opts.theme.page.baseline_grid.is_none());
    let bytes = render_pdf("A  \nB  \nC", &opts).unwrap();
    let fingerprint = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    assert_eq!((bytes.len(), fingerprint), (3296, 0xfb6e_259f_6c5b_594c));
}

#[test]
fn fractional_grid_phase_and_capacity_hold_across_pages_and_orientations() {
    let letters: Vec<String> = (0..80)
        .map(|index| char::from(b'A' + (index % 26) as u8).to_string())
        .collect();
    let source = letters.join("  \n");
    for (width, height, pitch, size) in [
        (360.0, 300.0, 13.333, 11.25),
        (520.0, 220.0, 16.125, 12.375),
    ] {
        let mut opts = options(pitch);
        opts.theme.page.size.width_pt = width;
        opts.theme.page.size.height_pt = height;
        opts.base_font_size = Some(size);
        opts.optimal_pagination = width > height;
        let pages = painted_pages(&render_pdf(&source, &opts).unwrap());
        assert!(pages.len() >= 3, "fixture must exercise page transitions");
        check_grid(&pages, &opts, f64::from(pitch)).unwrap();
        check_separate_rows(&pages).unwrap();
        assert_eq!(body_text(&pages), letters.concat());
        for page in &pages {
            let rows: Vec<_> = page
                .runs
                .iter()
                .filter(|run| is_body_baseline(run))
                .collect();
            assert!(
                rows.windows(2)
                    .all(|pair| pair[0].y > pair[1].y + PRECISION),
                "every source letter owns a distinct descending line"
            );
            assert!(
                rows.iter()
                    .all(|run| (run.size - f64::from(size)).abs() <= PRECISION),
                "grid must not shrink fonts"
            );
            let body_height = f64::from(
                height - opts.theme.page.margins.top_pt - opts.theme.page.margins.bottom_pt,
            );
            assert!(
                rows.len() <= (body_height / f64::from(pitch)).floor() as usize + 1,
                "page cannot contain more grid positions than its physical body"
            );
        }
    }
}

const MIXED: &str = "# HEADING\n\nALPHA BODY TEXT WITH MULTIPLE WORDS THAT WRAP INTO MORE THAN ONE LINE ON A NARROW PAGE.\n\n> QUOTE\n>\n> - LISTROOT\n>   - LISTCHILD\n\n```text\nCODEONE\nCODETWO\n```\n\n| HEADKEY | HEADVALUE |\n|---|---|\n| ROWONE | VALUEONE |\n| ROWTWO | VALUETWO |\n\nOMEGA\n";

#[test]
fn mixed_content_uses_one_phase_without_changing_font_sizes_or_content_order() {
    let opts = options(16.0);
    let bytes = render_pdf(MIXED, &opts).unwrap();
    let pages = painted_pages(&bytes);
    check_grid(&pages, &opts, 16.0).unwrap();
    check_separate_rows(&pages).unwrap();
    let painted = body_text(&pages);
    let mut previous = 0;
    for token in [
        "HEADING",
        "ALPHA",
        "QUOTE",
        "LISTROOT",
        "LISTCHILD",
        "CODEONE",
        "CODETWO",
        "HEADKEY",
        "HEADVALUE",
        "ROWONE",
        "VALUEONE",
        "ROWTWO",
        "VALUETWO",
        "OMEGA",
    ] {
        let at = painted
            .find(token)
            .unwrap_or_else(|| panic!("missing painted {token}: {painted}"));
        assert!(at >= previous, "painted source order changed at {token}");
        previous = at;
    }
    let mut disabled = opts.clone();
    disabled.theme.page.baseline_grid = None;
    let original = painted_pages(&render_pdf(MIXED, &disabled).unwrap());
    let sizes = |pages: &[PaintedPage]| -> BTreeSet<i64> {
        pages
            .iter()
            .flat_map(|page| &page.runs)
            .filter(|run| is_body_baseline(run))
            .map(|run| (run.size * 100.0).round() as i64)
            .collect()
    };
    assert_eq!(sizes(&pages), sizes(&original));
    assert!(
        check_grid(&original, &disabled, 16.0).is_err(),
        "negative control: ordinary layout is not already on the requested grid"
    );
}

#[test]
fn table_headers_and_page_notes_keep_the_page_grid() {
    for strict in [false, true] {
        for pitch in [13.333, 16.0] {
            assert_table_headers_and_page_notes_keep_the_page_grid(pitch, strict);
        }
    }
}

fn assert_table_headers_and_page_notes_keep_the_page_grid(pitch: f32, strict: bool) {
    let mut source = String::from("| HEADER | VALUE |\n|---|---|\n");
    for index in 0..36 {
        source.push_str(&format!("| ROW{index:02} | CELL{index:02} |\n"));
    }
    source.push_str("\nCLAIM[^n]\n\n[^n]: NOTEBODY\n");
    let mut opts = options(pitch);
    opts.strict_pagination = strict;
    let report = franken_markdown::render_pdf_reported(&source, &opts).unwrap();
    if strict {
        assert!(report.pagination.page_breaks.is_exact());
    }
    let pages = painted_pages(&report.bytes);
    assert!(pages.len() >= 3);
    // Repeated table headers are accessibility artifacts, but are painted
    // within the body and must still meet its grid and ink-clearance contract.
    // This fixture has no running bands; admit only its two known header cells
    // to the coordinate checks, while retaining logical content extraction.
    let mut visible_rows = pages.clone();
    for page in &mut visible_rows {
        for run in &mut page.runs {
            if matches!(run.text.as_str(), "HEADER" | "VALUE") {
                run.artifact = false;
            }
        }
    }
    check_grid(&visible_rows, &opts, f64::from(pitch)).unwrap();
    check_separate_rows(&visible_rows).unwrap();
    let painted = body_text(&pages);
    let header_copies = pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|run| run.text == "HEADER")
        .count();
    assert!(header_copies >= 3, "table headers actually repeat");
    assert_eq!(
        painted.matches("HEADER").count(),
        1,
        "only the source header belongs in the logical reading order"
    );
    let mut previous = 0;
    for index in 0..36 {
        let token = format!("ROW{index:02}");
        let at = painted.find(&token).unwrap();
        assert!(at >= previous);
        previous = at;
    }
    let locate = |needle: &str| {
        pages
            .iter()
            .enumerate()
            .find_map(|(index, page)| {
                page.runs
                    .iter()
                    .find(|run| run.text.contains(needle))
                    .map(|run| (index, run))
            })
            .unwrap()
    };
    let (claim_page, claim) = locate("CLAIM");
    let (note_page, note) = locate("NOTEBODY");
    assert_eq!(
        claim_page, note_page,
        "the grid must preserve the note's citing page"
    );
    assert!(note.y + note.cap_height * note.size < claim.y + claim.descent * claim.size);
    assert!(note.size < claim.size);
}

#[test]
fn figures_resume_the_body_grid_and_running_bands_keep_their_own_positions() {
    let mut opts = options(16.0);
    opts.theme.page.margins.top_pt = 44.0;
    opts.theme.page.margins.bottom_pt = 44.0;
    opts.running.header.left = Some("HEADER".into());
    opts.running.footer.center = Some("FOOTER {page}".into());
    opts.image_assets.push(PdfImageAsset::new("figure.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="43"><rect width="120" height="43" fill="#aa3344"/></svg>"##.to_vec()));
    let source = "BEFORE\n\n![FIGURE](figure.svg)\n\nAFTER\n";
    let bytes = render_pdf(source, &opts).unwrap();
    let pages = painted_pages(&bytes);
    check_grid(&pages, &opts, 16.0).unwrap();
    check_separate_rows(&pages).unwrap();
    assert_eq!(body_text(&pages), "BEFOREAFTER");
    assert!(
        pages.iter().any(|page| page.content.contains("/Figure")),
        "fixture emits a real figure region"
    );
    let body: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|run| is_body_baseline(run))
        .collect();
    assert!(
        body[0].y - body[1].y > 30.0,
        "figure space must not collapse"
    );
    let mut disabled = opts.clone();
    disabled.theme.page.baseline_grid = None;
    let original = painted_pages(&render_pdf(source, &disabled).unwrap());
    let chrome = |page: &PaintedPage| {
        page.runs
            .iter()
            .filter(|run| run.artifact)
            .map(|run| (run.text.clone(), run.x, run.y, run.size))
            .collect::<Vec<_>>()
    };
    assert!(!chrome(&pages[0]).is_empty());
    assert_eq!(chrome(&pages[0]), chrome(&original[0]));
}

#[test]
fn tiny_list_figures_reserve_visible_marker_ink_at_the_lower_body_edge() {
    for prefix in ["- ", "3. "] {
        for following_prose in [false, true] {
            let mut opts = options(16.0);
            opts.theme.page.size.height_pt = 320.0;
            opts.theme.page.margins.top_pt = 40.0;
            opts.theme.page.margins.bottom_pt = 40.0;
            opts.image_assets.push(PdfImageAsset::new(
                "tiny.svg",
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="#aa3344"/></svg>"##.to_vec(),
            ));
            let mut source = format!("{prefix}![TINY](tiny.svg)\n").repeat(16);
            if following_prose {
                source.push_str("\nAFTER\n");
            }
            let pages = painted_pages(&render_pdf(&source, &opts).unwrap());
            assert!(pages.len() >= 2, "markers must exercise page breaks");
            check_grid(&pages, &opts, 16.0).unwrap();
            let mut markers = 0;
            let mut images = 0;
            let mut lowest_marker = f64::INFINITY;
            for page in &pages {
                let origin = page.height - 40.0;
                let mut previous_bottom = f64::INFINITY;
                // In this fixture every visible glyph run is either a bullet,
                // an ordered marker, or AFTER. Do not drop nonalphabetic
                // markers just because the ordinary body oracle skips note
                // superscripts and other non-baseline annotations.
                for run in page.runs.iter().filter(|run| !run.artifact) {
                    let distance =
                        (((origin - run.y) / 16.0).round() * 16.0 - (origin - run.y)).abs();
                    assert!(distance <= PRECISION, "off-grid marker: {run:?}");
                    let top = run.y + run.cap_height * run.size;
                    let bottom = run.y + run.descent * run.size;
                    assert!(top <= origin + 0.025, "marker leaves top: {run:?}");
                    assert!(bottom >= 40.0 - 0.025, "marker leaves bottom: {run:?}");
                    assert!(
                        top <= previous_bottom + 0.025,
                        "marker or following prose overlaps the preceding row: {run:?}"
                    );
                    previous_bottom = bottom;
                    assert!((run.size - 11.0).abs() < PRECISION);
                    if run.text != "AFTER" {
                        markers += 1;
                        lowest_marker = lowest_marker.min(run.y);
                    }
                }
                // The supplied SVG is a unit square. Its emitted matrix,
                // rather than a layout estimate or structure-tree BBox, must
                // retain the natural 0.75pt dimensions at 96dpi.
                for line in page
                    .content
                    .lines()
                    .filter(|line| line.starts_with("q ") && line.ends_with(" cm"))
                {
                    let values: Vec<f64> = line
                        .split_whitespace()
                        .skip(1)
                        .take(6)
                        .map(|number| number.parse().unwrap())
                        .collect();
                    assert_eq!(&values[..4], &[0.75, 0.0, 0.0, -0.75]);
                    assert!(values[5] <= origin + 0.025);
                    assert!(values[5] - 0.75 >= 40.0 - 0.025);
                    images += 1;
                }
            }
            assert_eq!(markers, 16, "every list marker is visibly painted");
            assert_eq!(images, 16, "every unit-square figure is visibly painted");
            assert!(lowest_marker <= 88.0, "fixture reaches the lower body edge");
            if following_prose {
                assert_eq!(pages.last().unwrap().runs.last().unwrap().text, "AFTER");
            }
        }
    }
}

#[test]
fn separate_note_citations_fit_a_strict_two_line_paragraph_without_a_grid() {
    let source = "ALPHA[^a]  \nBETA[^b]\n\n[^a]: FIRSTNOTE\n\n[^b]: SECONDNOTE";
    let mut opts = options(16.0);
    opts.theme.page.baseline_grid = None;
    opts.optimal_pagination = true;
    opts.strict_pagination = true;
    opts.theme.page.size.height_pt = 148.0;
    opts.theme.page.margins = PageMargins {
        top_pt: 36.0,
        right_pt: 36.0,
        bottom_pt: 36.0,
        left_pt: 36.0,
    };
    // Two body lines, their paragraph gap, both notes and one separator fit
    // in 76pt. Charging a separator per citing line makes the paragraph look
    // overfull, and strict two-line minima cannot permit a one-line split.
    let rendered = franken_markdown::render_pdf_reported(source, &opts).unwrap();
    assert!(rendered.pagination.page_breaks.is_exact());
    let pages = painted_pages(&rendered.bytes);
    assert_eq!(pages.len(), 1);
    check_separate_rows(&pages).unwrap();
    let text = body_text(&pages);
    for token in ["ALPHA", "BETA", "FIRSTNOTE", "SECONDNOTE"] {
        assert_eq!(text.matches(token).count(), 1, "{token}");
    }
    assert!(
        !text.contains("Notes"),
        "the notes must stay at the page foot"
    );
    for token in ["FIRSTNOTE", "SECONDNOTE"] {
        let run = pages[0]
            .runs
            .iter()
            .find(|run| run.text.contains(token))
            .unwrap();
        assert_eq!(run.size, 9.35);
    }
}

#[test]
fn separate_citing_lines_share_one_separator_on_a_tight_grid_page() {
    let source = "ALPHA[^a]  \nBETA  \nGAMMA  \nDELTA[^b]\n\n[^a]: FIRSTNOTE\n\n[^b]: SECONDNOTE";
    for pitch in [16.0, 16.001] {
        for strict in [false, true] {
            let mut opts = options(pitch);
            opts.optimal_pagination = true;
            opts.strict_pagination = strict;
            opts.theme.page.size.height_pt = 48.0 + 12.0 * pitch;
            opts.theme.page.margins = PageMargins {
                top_pt: 24.0,
                right_pt: 24.0,
                bottom_pt: 24.0,
                left_pt: 24.0,
            };
            // The grid has room for the four body rows, paragraph spacing,
            // both note bodies and one separator. A separator per citing
            // line invents two extra grid rows and needlessly adds a page.
            let rendered = franken_markdown::render_pdf_reported(source, &opts).unwrap();
            assert!(rendered.pagination.page_breaks.is_exact());
            let pages = painted_pages(&rendered.bytes);
            assert_eq!(pages.len(), 1, "pitch={pitch}, strict={strict}");
            check_grid(&pages, &opts, f64::from(pitch)).unwrap();
            check_separate_rows(&pages).unwrap();
            let text = body_text(&pages);
            for token in ["ALPHA", "BETA", "GAMMA", "DELTA", "FIRSTNOTE", "SECONDNOTE"] {
                assert_eq!(text.matches(token).count(), 1, "{token}");
            }
            assert!(
                !text.contains("Notes"),
                "both notes must remain page-foot notes"
            );
            for token in ["FIRSTNOTE", "SECONDNOTE"] {
                let run = pages[0]
                    .runs
                    .iter()
                    .find(|run| run.text.contains(token))
                    .unwrap();
                assert_eq!(run.size, 9.35);
            }
            assert_eq!(
                rendered.bytes,
                render_pdf_document_emitted(
                    &parse_markdown(source),
                    &opts,
                    PdfEmitOptions::monolithic()
                )
                .unwrap(),
            );
        }
    }
}

#[test]
fn long_fractional_page_note_keeps_the_original_page_phase() {
    let mut opts = options(13.337);
    opts.theme.page.size.height_pt = 14_400.0;
    // 400 note lines fit within the allowed page-note share of this legal
    // tall page. Summing their pitch as f32 drifts by almost 0.02pt; an exact
    // grid must preserve the page phase rather than inheriting that sum.
    let mut source = String::from("CLAIM[^n]\n\n[^n]: NOTE000  \n");
    for index in 1..400 {
        source.push_str(&format!("    NOTE{index:03}"));
        source.push_str(if index == 399 { "\n" } else { "  \n" });
    }
    let pages = painted_pages(&render_pdf(&source, &opts).unwrap());
    assert_eq!(pages.len(), 1, "the note fits its citing page");
    check_grid(&pages, &opts, 13.337).unwrap();
    check_separate_rows(&pages).unwrap();
    let painted = body_text(&pages);
    let mut previous = painted.find("CLAIM").unwrap();
    for index in 0..400 {
        let token = format!("NOTE{index:03}");
        let at = painted.find(&token).unwrap();
        assert!(
            at > previous,
            "note content must be painted in source order"
        );
        previous = at;
    }
    let note = pages[0]
        .runs
        .iter()
        .find(|run| run.text.contains("NOTE000"))
        .unwrap();
    assert!(note.size < 11.0, "the fixture must use a page-foot note");
}

#[test]
fn chunked_and_monolithic_grid_outputs_are_identical() {
    let source = MIXED.repeat(5);
    let opts = options(16.0);
    let document = parse_markdown(&source);
    let chunked = render_pdf_document_emitted(&document, &opts, PdfEmitOptions::default()).unwrap();
    let monolithic =
        render_pdf_document_emitted(&document, &opts, PdfEmitOptions::monolithic()).unwrap();
    assert_eq!(chunked, monolithic);
    assert_eq!(chunked, render_pdf(&source, &opts).unwrap());
    check_grid(&painted_pages(&chunked), &opts, 16.0).unwrap();
}

#[test]
fn strict_grid_preserves_painted_paragraph_minima_and_heading_keeps() {
    let letters: Vec<_> = ('A'..='Z').map(|letter| letter.to_string()).collect();
    let source = format!(
        "# FIRST\n\n{}\n\n# SECOND\n\na  \nb  \nc  \nd",
        letters.join("  \n")
    );
    for pitch in [13.333, 16.0] {
        let mut opts = options(pitch);
        opts.strict_pagination = true;
        let report = franken_markdown::render_pdf_reported(&source, &opts).unwrap();
        assert!(report.pagination.page_breaks.is_exact());
        let pages = painted_pages(&report.bytes);
        assert!(
            pages.len() >= 3,
            "exercise first, middle and last paragraph fragments"
        );
        check_grid(&pages, &opts, f64::from(pitch)).unwrap();
        check_separate_rows(&pages).unwrap();
        let fragments: Vec<String> = pages
            .iter()
            .map(|page| {
                page.runs
                    .iter()
                    .filter(|run| {
                        !run.artifact
                            && run.text.len() == 1
                            && run.text.as_bytes()[0].is_ascii_uppercase()
                    })
                    .map(|run| run.text.as_str())
                    .collect()
            })
            .filter(|fragment: &String| !fragment.is_empty())
            .collect();
        assert!(fragments.len() >= 3);
        assert_eq!(fragments.concat(), letters.concat());
        assert!(fragments.iter().all(|fragment| fragment.len() >= 2));
        let locate = |token: &str| {
            pages
                .iter()
                .position(|page| {
                    page.runs
                        .iter()
                        .any(|run| !run.artifact && run.text == token)
                })
                .unwrap()
        };
        assert_eq!(locate("FIRST"), locate("A"));
        assert_eq!(locate("SECOND"), locate("a"));
        assert_eq!(
            report.bytes,
            render_pdf_document_emitted(
                &parse_markdown(&source),
                &opts,
                PdfEmitOptions::monolithic()
            )
            .unwrap(),
        );
    }
}

#[test]
fn short_pages_use_their_last_printable_grid_row() {
    let mut opts = options(39.0);
    opts.theme.page.size.height_pt = 144.0;
    opts.theme.page.margins.top_pt = 36.0;
    opts.theme.page.margins.bottom_pt = 36.0;
    // A 72pt body with a 39pt pitch has exactly one printable baseline.
    let pages = painted_pages(&render_pdf("FIRST\n\nSECOND", &opts).unwrap());
    assert_eq!(pages.len(), 2);
    assert_eq!(body_text(&pages), "FIRSTSECOND");
    check_grid(&pages, &opts, 39.0).unwrap();
    check_separate_rows(&pages).unwrap();

    opts.theme.page.baseline_grid = Some(BaselineGrid::from_points(100.0).unwrap());
    let error = render_pdf("FIRST", &opts).unwrap_err().to_string();
    assert!(error.contains("pdf_baseline_grid"), "{error}");
}

#[test]
fn invalid_grids_and_incompatible_layout_constraints_fail_explicitly() {
    for pitch in [0.0, -1.0, 0.5, 145.0, f64::NAN, f64::INFINITY] {
        assert!(
            BaselineGrid::from_points(pitch).is_err(),
            "invalid pitch {pitch}"
        );
    }
    let mut opts = options(16.0);
    opts.fit_to_pages = Some(1);
    let error = render_pdf("A", &opts).unwrap_err().to_string();
    assert!(error.contains("pdf_baseline_grid_incompatible:"), "{error}");
    opts.fit_to_pages = None;
    opts.theme.page.size.height_pt = 80.0;
    opts.theme.page.margins.top_pt = 36.0;
    opts.theme.page.margins.bottom_pt = 36.0;
    let error = render_pdf("A", &opts).unwrap_err().to_string();
    assert!(
        error.contains("baseline_grid"),
        "grid overflow must be explicit: {error}"
    );
}

#[test]
fn emitted_coordinate_checks_reject_off_grid_and_overlapping_negative_controls() {
    let opts = options(16.0);
    let pages = painted_pages(&render_pdf("A  \nB  \nC", &opts).unwrap());
    check_grid(&pages, &opts, 16.0).unwrap();
    check_separate_rows(&pages).unwrap();
    let mut shifted = pages.clone();
    shifted[0].runs[0].y += 3.0;
    assert!(check_grid(&shifted, &opts, 16.0).is_err());
    let mut overlap = pages;
    overlap[0].runs[1].y = overlap[0].runs[0].y - 0.5;
    assert!(
        check_separate_rows(&overlap).is_err(),
        "independent font-bound check must detect colliding rows"
    );
}

#[derive(Clone, Copy, Debug)]
struct CheckboxInk {
    bottom: f64,
    top: f64,
}

/// Reuse the emitted-path/stroke reader above, keeping vector bounds separate
/// from the font-only text oracle.
fn emitted_checkbox_ink(content: &str) -> Vec<CheckboxInk> {
    painted_checkboxes(content)
        .into_iter()
        .map(|(bottom, top)| CheckboxInk { bottom, top })
        .collect()
}

fn check_task_checkbox_ink(pages: &[PaintedPage], opts: &PdfOptions) -> Result<usize, String> {
    let mut count = 0;
    for (page_index, page) in pages.iter().enumerate() {
        let boxes = emitted_checkbox_ink(&page.content);
        let labels: Vec<_> = page
            .runs
            .iter()
            .filter(|run| !run.artifact && run.text.starts_with("TASK"))
            .collect();
        if boxes.len() != labels.len() {
            return Err(format!(
                "page {page_index}: {} boxes but {} task labels",
                boxes.len(),
                labels.len()
            ));
        }
        let mut rows: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
        for run in page.runs.iter().filter(|run| is_body_baseline(run)) {
            let row = rows
                .entry((run.y * 100.0).round() as i64)
                .or_insert((f64::INFINITY, f64::NEG_INFINITY));
            row.0 = row.0.min(run.y + run.descent * run.size);
            row.1 = row.1.max(run.y + run.cap_height * run.size);
        }
        for (ink, label) in boxes.iter().zip(labels) {
            let top = page.height - f64::from(opts.theme.page.margins.top_pt);
            let bottom = f64::from(opts.theme.page.margins.bottom_pt);
            if ink.top > top + PRECISION || ink.bottom < bottom - PRECISION {
                return Err(format!(
                    "page {page_index}: checkbox {ink:?} leaves body {bottom}..{top}"
                ));
            }
            let row = rows.get_mut(&((label.y * 100.0).round() as i64)).unwrap();
            row.0 = row.0.min(ink.bottom);
            row.1 = row.1.max(ink.top);
        }
        let rows: Vec<_> = rows.values().collect();
        for pair in rows.windows(2) {
            if pair[0].1 > pair[1].0 + PRECISION {
                return Err(format!(
                    "page {page_index}: checkbox/text rows overlap: {pair:?}"
                ));
            }
        }
        count += boxes.len();
    }
    Ok(count)
}

fn small_task_options() -> PdfOptions {
    let mut opts = options(1.0);
    opts.base_font_size = Some(6.0);
    opts.use_theme_spacing = true;
    opts.theme.spacing.line_height = 1.0;
    opts.theme.page.size.height_pt = 144.0;
    opts
}

#[test]
fn task_checkboxes_fit_small_type_grid_without_clipping_or_row_overlap() {
    let source: String = (0..48)
        .map(|row| {
            let state = if row % 2 == 0 { " " } else { "x" };
            format!("- [{state}] TASK{row:03}\n")
        })
        .collect();
    let opts = small_task_options();
    let pdf = render_pdf(&source, &opts).unwrap();
    let pages = painted_pages(&pdf);
    assert!(
        pages.len() >= 3,
        "fixture must exercise repeated page edges"
    );
    check_grid(&pages, &opts, 1.0).unwrap();
    assert_eq!(check_task_checkbox_ink(&pages, &opts).unwrap(), 48);
    assert_eq!(
        body_text(&pages),
        (0..48)
            .map(|row| format!("TASK{row:03}"))
            .collect::<String>()
    );
    assert!(
        pages
            .iter()
            .flat_map(|page| &page.runs)
            .filter(|run| is_body_baseline(run))
            .all(|run| (run.size - 6.0).abs() < PRECISION),
        "checkbox clearance must not change requested type size"
    );
    assert_eq!(pdf, render_pdf(&source, &opts).unwrap());

    let monolithic = render_pdf_document_emitted(
        &parse_markdown(&source),
        &opts,
        PdfEmitOptions::monolithic(),
    )
    .unwrap();
    assert_eq!(
        pdf, monolithic,
        "both PDF writers use the same measured rows"
    );
}

#[test]
fn continued_task_notes_keep_vector_ink_inside_the_shared_grid() {
    let mut source = String::from("CLAIM[^tasks]\n\n[^tasks]:\n");
    for row in 0..36 {
        let state = if row % 2 == 0 { " " } else { "x" };
        source.push_str(&format!("    - [{state}] TASK{row:03}\n"));
    }
    let mut opts = small_task_options();
    opts.split_footnotes = true;
    let pdf = render_pdf(&source, &opts).unwrap();
    let pages = painted_pages(&pdf);
    assert!(pages.len() >= 3, "long note must actually continue");
    assert!(
        !body_text(&pages).contains("Notes"),
        "fixture must exercise page notes rather than endnote fallback"
    );
    check_grid(&pages, &opts, 1.0).unwrap();
    assert_eq!(check_task_checkbox_ink(&pages, &opts).unwrap(), 36);
    let labels: Vec<_> = pages
        .iter()
        .flat_map(|page| &page.runs)
        .filter(|run| run.text.starts_with("TASK"))
        .collect();
    assert_eq!(
        labels
            .iter()
            .map(|run| run.text.as_str())
            .collect::<String>(),
        (0..36)
            .map(|row| format!("TASK{row:03}"))
            .collect::<String>()
    );
    assert!(labels.iter().all(|run| run.size < 6.0));
    assert_eq!(pdf, render_pdf(&source, &opts).unwrap());
}

#[test]
fn checkbox_ink_oracle_rejects_paths_outside_the_body() {
    let opts = small_task_options();
    let pdf = render_pdf("- [ ] TASK000\n- [x] TASK001\n", &opts).unwrap();
    let mut pages = painted_pages(&pdf);
    assert_eq!(check_task_checkbox_ink(&pages, &opts).unwrap(), 2);
    // Move only the actual checkbox path coordinates. Text matrices, font
    // metrics and the source remain untouched, so a text-only oracle misses it.
    let page = &mut pages[0];
    let original = page
        .content
        .lines()
        .find(|line| !emitted_checkbox_ink(line).is_empty())
        .unwrap()
        .to_owned();
    let mut shifted = String::new();
    for operation in pdf_content::operations(&original) {
        for (index, operand) in operation.operands.iter().enumerate() {
            if matches!(operation.operator, "m" | "l" | "c") && index % 2 == 1 {
                shifted.push_str(&format!("{} ", operand.parse::<f64>().unwrap() + 100.0));
            } else {
                shifted.push_str(operand);
                shifted.push(' ');
            }
        }
        shifted.push_str(operation.operator);
        shifted.push(' ');
    }
    page.content = page.content.replacen(&original, shifted.trim_end(), 1);
    assert!(
        check_task_checkbox_ink(&pages, &opts).is_err(),
        "the emitted-path oracle must reject a checkbox above the top margin"
    );
}

#[test]
fn task_figure_labels_keep_their_own_measured_checkbox_size() {
    let mut opts = small_task_options();
    opts.image_assets.push(PdfImageAsset::new(
        "tiny.svg",
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="#aa3344"/></svg>"##.to_vec(),
    ));
    let source = "- [ ] ![TINY](tiny.svg)\n- [x] ![TINY](tiny.svg)\n".repeat(20);
    let pages = painted_pages(&render_pdf(&source, &opts).unwrap());
    assert!(pages.len() >= 3);
    let mut count = 0;
    for page in &pages {
        let boxes = emitted_checkbox_ink(&page.content);
        let mut previous_bottom = page.height - f64::from(opts.theme.page.margins.top_pt);
        for ink in &boxes {
            assert!(
                ink.top <= previous_bottom + PRECISION,
                "figure marker leaves the body or overlaps its preceding row: {ink:?}"
            );
            assert!(ink.bottom >= f64::from(opts.theme.page.margins.bottom_pt) - PRECISION);
            assert!(
                ink.top - ink.bottom >= 5.5 - PRECISION,
                "a tiny figure must not shrink the checkbox"
            );
            previous_bottom = ink.bottom;
        }
        count += boxes.len();
    }
    assert_eq!(count, 40, "each figure owns one visible task marker");
}

#[test]
fn tight_theme_leading_contains_task_ink_without_a_grid() {
    let source: String = (0..48)
        .map(|row| {
            let state = if row % 2 == 0 { " " } else { "x" };
            format!("- [{state}] TASK{row:03}\n")
        })
        .collect();
    let mut opts = small_task_options();
    opts.theme.page.baseline_grid = None;
    let pdf = render_pdf(&source, &opts).unwrap();
    let pages = painted_pages(&pdf);
    assert!(pages.len() >= 3);
    assert_eq!(check_task_checkbox_ink(&pages, &opts).unwrap(), 48);
    assert_eq!(
        body_text(&pages),
        (0..48)
            .map(|row| format!("TASK{row:03}"))
            .collect::<String>()
    );
    assert_eq!(pdf, render_pdf(&source, &opts).unwrap());
}
