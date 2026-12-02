//! Default PDF pagination keeps complete heading text and its underline on the
//! same page. Decode emitted page resources, CIDs and rule strokes independently
//! of layout/planner helpers, so an orphan underline cannot satisfy the check.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use franken_markdown::{
    BaselineGrid, Block, PageMargins, PdfEmitOptions, PdfImageAsset, PdfOptions, parse_markdown,
    render_pdf, render_pdf_document, render_pdf_document_emitted, render_pdf_document_reported,
};
use std::collections::BTreeMap;

struct PaintedPage {
    text: String,
    rules: Vec<[f32; 4]>,
    figure_transforms: Vec<[f32; 6]>,
}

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
            .rposition(|part| part == marker)
            .unwrap();
        let xref = std::str::from_utf8(&bytes[at + marker.len()..])
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut lines = std::str::from_utf8(&bytes[xref..]).unwrap().lines();
        assert_eq!(lines.next(), Some("xref"));
        let section: Vec<_> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(section[0], "0");
        let count: usize = section[1].parse().unwrap();
        let offsets = lines
            .take(count)
            .map(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                if fields[2] == "n" {
                    fields[0].parse().unwrap()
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
            .filter(|&at| at > start)
            .min()
            .unwrap_or(self.xref);
        let header = format!("{id} 0 obj\n");
        let object = &self.bytes[start..end];
        assert!(
            object.starts_with(header.as_bytes()),
            "xref must point to the actual object"
        );
        &object[header.len()..]
    }

    fn dictionary(&self, id: usize) -> &'a str {
        let object = self.body(id);
        let end = object
            .windows(8)
            .position(|part| part == b"\nstream\n")
            .unwrap_or(object.len());
        std::str::from_utf8(&object[..end]).unwrap()
    }

    fn stream(&self, id: usize) -> String {
        let object = self.body(id);
        let at = object
            .windows(8)
            .position(|part| part == b"\nstream\n")
            .unwrap();
        let dictionary = std::str::from_utf8(&object[..at]).unwrap();
        let length = integer_after(dictionary, "/Length ");
        let payload = &object[at + 8..at + 8 + length];
        let bytes = if dictionary.contains("/FlateDecode") {
            franken_markdown::zlib_decompress(payload, 1 << 24).unwrap()
        } else {
            assert!(
                !dictionary.contains("/Filter"),
                "extend the decoder for a new stream filter"
            );
            payload.to_vec()
        };
        String::from_utf8(bytes).unwrap()
    }
}

fn integer_after(dictionary: &str, key: &str) -> usize {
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

fn unicode_map(objects: &Objects<'_>, font: usize) -> BTreeMap<u16, String> {
    let cmap = objects.stream(integer_after(objects.dictionary(font), "/ToUnicode "));
    let mut chars = false;
    let mut map = BTreeMap::new();
    for line in cmap.lines() {
        if line.ends_with(" beginbfchar") {
            chars = true;
            continue;
        }
        if line == "endbfchar" {
            chars = false;
            continue;
        }
        if !chars {
            continue;
        }
        let entries: Vec<_> = line.split_whitespace().collect();
        let id = u16::from_str_radix(entries[0].trim_matches(['<', '>']), 16).unwrap();
        let encoded = entries[1].trim_matches(['<', '>']);
        let units = encoded
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|part| u16::from_str_radix(std::str::from_utf8(part).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        map.insert(id, String::from_utf16(&units).unwrap());
    }
    assert!(
        !map.is_empty(),
        "painted font must have a selectable glyph map"
    );
    map
}

fn painted_text(content: &str, fonts: &BTreeMap<&str, BTreeMap<u16, String>>) -> String {
    let mut painted = String::new();
    let mut font = None;
    let mut mode = 0;
    let mut in_text = false;
    for operation in pdf_content::operations(content) {
        match operation.operator {
            "BT" => {
                assert!(!in_text);
                in_text = true;
            }
            "ET" => {
                assert!(in_text);
                in_text = false;
            }
            "Tf" => font = Some(&fonts[operation.operands[0]]),
            "Tr" => mode = operation.operands[0].parse::<u8>().unwrap(),
            "Tj" | "TJ" => {
                assert!(in_text);
                let glyphs = pdf_content::glyph_ids(&operation);
                if mode != 3 {
                    let font = font.expect("painted glyph needs an active font");
                    for id in glyphs {
                        painted.push_str(font.get(&id).expect("painted glyph needs Unicode"));
                    }
                }
            }
            _ => {}
        }
    }
    assert!(!in_text);
    painted
}

#[test]
fn text_decoder_keeps_continuing_objects_and_ignores_replacement_metadata() {
    let fonts = BTreeMap::from([(
        "/F1",
        BTreeMap::from([
            (1, "A".to_owned()),
            (2, "B".to_owned()),
            (3, "hidden".to_owned()),
        ]),
    )]);
    let content = "BT /F1 11 Tf 1 0 0 1 24 80 Tm
        /Lbl << /MCID 0 >> BDC /Span << /ActualText <FEFF0058> >> BDC
        [<0001>] TJ EMC EMC
        /P << /MCID 1 >> BDC /Span << /ActualText (BT ET Tj) >> BDC
\
        <0002> Tj EMC EMC
ET
        BT /F1 11 Tf 3 Tr <0003> Tj 0 Tr ET";
    assert_eq!(painted_text(content, &fonts), "AB");
}

fn painted_pages(pdf: &[u8]) -> Vec<PaintedPage> {
    let objects = Objects::new(pdf);
    let page_tree = (1..objects.offsets.len())
        .find(|&id| objects.dictionary(id).contains("/Type /Pages "))
        .unwrap();
    let kids = objects
        .dictionary(page_tree)
        .split_once("/Kids [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .collect::<Vec<_>>();
    assert_eq!(kids.len() % 3, 0);
    let mut page_text = Vec::new();
    for kid in kids.as_chunks::<3>().0 {
        assert_eq!(&kid[1..], &["0", "R"]);
        let page = objects.dictionary(kid[0].parse().unwrap());
        let resources = page
            .split_once("/Font <<")
            .unwrap()
            .1
            .split_once(">>")
            .unwrap()
            .0
            .split_whitespace()
            .collect::<Vec<_>>();
        assert_eq!(resources.len() % 4, 0);
        let fonts = resources
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| (entry[0], unicode_map(&objects, entry[1].parse().unwrap())))
            .collect::<BTreeMap<_, _>>();
        let content = objects.stream(integer_after(page, "/Contents "));
        let painted = painted_text(&content, &fonts);
        page_text.push(PaintedPage {
            text: painted.chars().filter(|c| !c.is_whitespace()).collect(),
            rules: content
                .lines()
                .filter(|line| line.contains(" RG 0.7 w ") && line.ends_with(" l S"))
                .map(|line| {
                    let words: Vec<_> = line.split_whitespace().collect();
                    let from = words.iter().position(|word| *word == "m").unwrap();
                    let to = words.iter().position(|word| *word == "l").unwrap();
                    [from - 2, from - 1, to - 2, to - 1].map(|index| words[index].parse().unwrap())
                })
                .collect(),
            figure_transforms: content
                .split("/Figure <<")
                .skip(1)
                .map(|figure| {
                    let figure = figure.split_once("BDC").unwrap().1;
                    let figure = figure.split_once("EMC").unwrap().0;
                    let words: Vec<_> = figure.split_whitespace().collect();
                    let matrix = words.iter().position(|word| *word == "cm").unwrap();
                    assert!(matrix >= 6, "a figure requires a complete transform");
                    std::array::from_fn(|index| words[matrix - 6 + index].parse().unwrap())
                })
                .collect(),
        });
    }
    page_text
}

fn small_options() -> PdfOptions {
    let mut options = PdfOptions::default();
    options.theme.page.size.width_pt = 240.0;
    options.theme.page.size.height_pt = 250.0;
    options.theme.page.margins = PageMargins {
        top_pt: 24.0,
        right_pt: 24.0,
        bottom_pt: 24.0,
        left_pt: 24.0,
    };
    options
}

fn page_of(pages: &[PaintedPage], text: &str) -> usize {
    let matching: Vec<_> = pages
        .iter()
        .enumerate()
        .filter(|(_, page)| page.text.contains(text))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(matching.len(), 1, "{text} must occur on exactly one page");
    matching[0]
}

#[test]
fn default_short_sections_keep_the_title_rule_and_first_content_together() {
    for (options, count, max_pages) in [(PdfOptions::default(), 20, 3), (small_options(), 5, 2)] {
        let source = "# MAINHEADING\n\n".to_string()
            + &(0..count)
                .map(|index| format!("## SECTION{index:02}\n\nBODY{index:02}\n\n"))
                .collect::<String>();
        let pdf = render_pdf(&source, &options).unwrap();
        let pages = painted_pages(&pdf);
        assert!(
            pages.len() <= max_pages,
            "an orphan heading must not consume an extra page"
        );
        assert_eq!(page_of(&pages, "MAINHEADING"), page_of(&pages, "BODY00"));
        for index in 0..count {
            assert_eq!(
                page_of(&pages, &format!("SECTION{index:02}")),
                page_of(&pages, &format!("BODY{index:02}"))
            );
        }
        for page in &pages {
            let headings = page.text.matches("SECTION").count()
                + usize::from(page.text.contains("MAINHEADING"));
            assert_eq!(
                page.rules.len(),
                headings,
                "a heading and its painted underline belong on the same page: {}",
                page.text
            );
        }
        let doc = parse_markdown(&source);
        assert_eq!(
            pdf,
            render_pdf_document_emitted(&doc, &options, PdfEmitOptions::default()).unwrap()
        );
        assert_eq!(
            pdf,
            render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
        );
    }
}

#[test]
fn a_complete_heading_and_figure_uses_the_available_first_page_without_rescaling() {
    let introduction = "INTRODUCTION explains the measured figure and its complete source content. \
        This technical report keeps the section heading, diagram and annotations together.";
    for with_note in [false, true] {
        let mut options = PdfOptions::default();
        for name in ["FIRST", "SECOND"] {
            options.image_assets.push(PdfImageAsset::new(
                format!("{name}.svg"),
                format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="500" viewBox="0 0 600 500"><rect width="600" height="500" fill="#eef3fa"/><text x="20" y="50" font-size="22">{name}FIGURE</text><text x="20" y="480" font-size="22">{name}BOTTOM</text></svg>"##
                )
                .into_bytes(),
            ));
        }
        let source = format!(
            "# TECHNICALREPORT\n\n{introduction}{}\n\n\
             ## FIRSTSECTION\n\n![First figure](FIRST.svg)\n\n\
             ## SECONDSECTION\n\n![Second figure](SECOND.svg)\n\nTAILMARKER\n{}",
            if with_note { "[^n]" } else { "" },
            if with_note {
                "\n[^n]: FOOTNOTECONTENT remains on the introduction page.\n"
            } else {
                ""
            }
        );
        let pdf = render_pdf(&source, &options).unwrap();
        let pages = painted_pages(&pdf);
        assert_eq!(
            pages.len(),
            2,
            "a complete figure satisfies its heading's keep; a sparse introduction must not consume a third page"
        );
        for text in [
            "TECHNICALREPORT",
            "INTRODUCTION",
            "FIRSTSECTION",
            "FIRSTFIGURE",
            "FIRSTBOTTOM",
        ] {
            assert_eq!(page_of(&pages, text), 0, "{text}");
        }
        for text in [
            "SECONDSECTION",
            "SECONDFIGURE",
            "SECONDBOTTOM",
            "TAILMARKER",
        ] {
            assert_eq!(page_of(&pages, text), 1, "{text}");
        }
        if with_note {
            assert_eq!(page_of(&pages, "FOOTNOTECONTENT"), 0);
        }
        for (page, heading_rules) in [(&pages[0], 2), (&pages[1], 1)] {
            assert_eq!(
                page.rules
                    .iter()
                    .filter(|[left, _, right, _]| (left - 72.0).abs() < 0.001
                        && (right - 540.0).abs() < 0.001)
                    .count(),
                heading_rules,
                "each heading must retain its full-measure underline"
            );
        }
        // The page-foot separator is a separate, short rule. It must not be
        // mistaken for a third heading underline or mask a missing underline.
        assert_eq!(pages[0].rules.len(), 2 + usize::from(with_note));
        assert_eq!(pages[1].rules.len(), 1);
        for page in &pages {
            assert_eq!(page.figure_transforms.len(), 1);
            let [a, b, c, d, x, top] = page.figure_transforms[0];
            // Independent source geometry: 600 x 500 CSS pixels are 450 x
            // 375 points at 96 dpi, smaller than the 468 x 648 point body.
            // Pulling the figure onto page one must not shrink it or change
            // the native figure transform to satisfy the page-count check.
            for (actual, expected) in [(a, 0.75), (b, 0.0), (c, 0.0), (d, -0.75), (x, 72.0)] {
                assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
            }
            assert!(top <= 720.001 && top - 375.0 >= 71.999, "{top}");
        }
        let doc = parse_markdown(&source);
        assert_eq!(
            pdf,
            render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
        );
    }
}

#[test]
fn a_definition_term_does_not_satisfy_its_heading_without_the_definition() {
    let mut options = small_options();
    options.theme.page.size.height_pt = 220.0;
    let preceding = (0..7)
        .map(|index| format!("PRE{index:02}"))
        .collect::<Vec<_>>()
        .join("  \n");
    let source = format!(
        "{preceding}\n\n## TERMINOLOGY\n\nTERMWORD\n: DEFINITIONBODY explains the complete term and retains its meaning.\n"
    );
    let doc = parse_markdown(&source);
    let mut term_only = doc.clone();
    let item = term_only
        .blocks
        .iter_mut()
        .find_map(|block| match block {
            Block::DefinitionList(items) => items.first_mut(),
            _ => None,
        })
        .expect("the fixture must contain a real definition list");
    item.definitions.clear();
    let control = painted_pages(&render_pdf_document(&term_only, &options).unwrap());
    assert_eq!(
        control.len(),
        1,
        "the heading and term fit without a definition"
    );
    assert_eq!(page_of(&control, "TERMWORD"), 0);

    let pages = painted_pages(&render_pdf_document(&doc, &options).unwrap());
    assert_eq!(pages.len(), 2);
    assert_eq!(page_of(&pages, "TERMINOLOGY"), 1);
    assert_eq!(page_of(&pages, "TERMWORD"), 1);
    assert_eq!(page_of(&pages, "DEFINITIONBODY"), 1);
}

#[test]
fn mixed_heading_followers_and_page_notes_remain_with_their_headings() {
    let mut source = String::from("# MAINHEADING\n\n");
    let mut options = small_options();
    options.theme.page.size.height_pt = 380.0;
    options.image_assets.push(PdfImageAsset::new("tile.svg", br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="60" viewBox="0 0 80 60"><rect width="80" height="60" fill="#eee"/><text x="4" y="30" font-size="12">FIGURE</text></svg>"##.to_vec()));
    let mut followers = Vec::new();
    for index in 0..15 {
        source.push_str(&format!("## SECTION{index:02}\n\n"));
        let label = match index % 5 {
            0 => {
                source.push_str(&format!("BODY{index:02}[^n{index}]\n\n"));
                format!("BODY{index:02}")
            }
            1 => {
                source.push_str(&format!(
                    "| TABLE{index:02} | Value |\n|---|---|\n| ROW{index:02} | 42 |\n\n"
                ));
                format!("TABLE{index:02}")
            }
            2 => {
                source.push_str(&format!("- LIST{index:02}\n- TAIL{index:02}\n\n"));
                format!("LIST{index:02}")
            }
            3 => {
                source.push_str(&format!("> QUOTE{index:02}\n\n"));
                format!("QUOTE{index:02}")
            }
            _ => {
                source.push_str("![A figure](tile.svg)\n\n");
                // Repeated artwork is associated with its section below by
                // checking its first visible word after the section heading.
                String::from("FIGURE")
            }
        };
        followers.push(label);
    }
    for index in (0..15).step_by(5) {
        source.push_str(&format!(
            "[^n{index}]: NOTE{index:02} retained at the page foot.\n\n"
        ));
    }
    let pdf = render_pdf(&source, &options).unwrap();
    let pages = painted_pages(&pdf);
    assert_eq!(page_of(&pages, "MAINHEADING"), page_of(&pages, "BODY00"));
    for (index, follower) in followers.iter().enumerate() {
        let heading = format!("SECTION{index:02}");
        let page = &pages[page_of(&pages, &heading)];
        let after_heading = page.text.split_once(&heading).unwrap().1;
        let section = after_heading.split("SECTION").next().unwrap();
        assert!(
            section.contains(follower),
            "{heading} must retain its first content: {}",
            page.text
        );
        if index % 5 == 0 {
            assert_eq!(
                page_of(&pages, follower),
                page_of(&pages, &format!("NOTE{index:02}"))
            );
        }
    }
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/S /Figure").count(), 3);
    assert_eq!(raw.matches("/S /LI").count(), 6);
}

#[test]
fn a_wrapped_heading_that_fits_moves_as_a_whole_with_its_first_body_line() {
    let mut options = small_options();
    options.theme.page.size.height_pt = 300.0;
    let words: Vec<_> = (0..6).map(|index| format!("TITLE{index:02}")).collect();
    let source = (0..7)
        .map(|index| format!("PRE{index:02}\n\n"))
        .collect::<String>()
        + &format!("# {}\n\nBODYAFTER\n\nEND\n", words.join(" "));
    let pages = painted_pages(&render_pdf(&source, &options).unwrap());
    let heading_page = page_of(&pages, &words[0]);
    assert!(
        heading_page > 0,
        "the fixture must move the heading past preceding content"
    );
    for word in &words {
        assert_eq!(page_of(&pages, word), heading_page);
    }
    assert_eq!(page_of(&pages, "BODYAFTER"), heading_page);
    assert_eq!(pages[heading_page].rules.len(), 1);
}

#[test]
fn explicit_breaks_win_and_oversized_headings_still_make_progress() {
    let mut doc = parse_markdown("# BEFORE\n\n# AFTER\n\nBODY\n");
    doc.blocks.insert(1, Block::PageBreak);
    let pages = painted_pages(&render_pdf_document(&doc, &PdfOptions::default()).unwrap());
    assert_eq!(pages.len(), 2);
    assert_eq!(page_of(&pages, "BEFORE"), 0);
    assert_eq!(page_of(&pages, "AFTER"), 1);
    assert_eq!(page_of(&pages, "BODY"), 1);
    assert_eq!(pages[0].rules.len(), 1);
    assert_eq!(pages[1].rules.len(), 1);

    let words: Vec<_> = (0..60).map(|index| format!("H{index:03}")).collect();
    let source = format!("# {}\n\nBODYAFTER\n", words.join(" "));
    let pages = painted_pages(&render_pdf(&source, &small_options()).unwrap());
    assert!(
        pages.len() > 2 && pages.len() < 20,
        "an oversized heading must paginate with bounded progress"
    );
    assert!(pages.iter().all(|page| !page.text.is_empty()));
    assert_eq!(
        pages
            .iter()
            .map(|page| page.text.as_str())
            .collect::<String>(),
        words.join("") + "BODYAFTER"
    );
    assert_eq!(pages.iter().map(|page| page.rules.len()).sum::<usize>(), 1);
}

#[test]
fn exact_heading_keeps_yield_to_explicit_document_and_chapter_breaks() {
    let mut chapter_break = parse_markdown("# BEFORE\n\n# AFTER\n\nBODY\n");
    chapter_break.blocks.insert(1, Block::PageBreak);
    let authored_break = parse_markdown("# BEFORE\n\n<!-- pagebreak -->\n\n# AFTER\n\nBODY\n");
    for document in [&chapter_break, &authored_break] {
        for strict in [false, true] {
            let options = PdfOptions {
                optimal_pagination: !strict,
                strict_pagination: strict,
                ..PdfOptions::default()
            };
            let rendered =
                render_pdf_document_reported(document, &options, PdfEmitOptions::default())
                    .expect("an explicit break must not conflict with inferred heading keeps");
            assert!(rendered.pagination.page_breaks.is_exact());
            let pages = painted_pages(&rendered.bytes);
            assert_eq!(pages.len(), 2);
            assert_eq!(page_of(&pages, "BEFORE"), 0);
            assert_eq!(page_of(&pages, "AFTER"), 1);
            assert_eq!(page_of(&pages, "BODY"), 1);
            assert_eq!(pages[0].rules.len(), 1);
            assert_eq!(pages[1].rules.len(), 1);
            assert_eq!(
                rendered,
                render_pdf_document_reported(document, &options, PdfEmitOptions::monolithic())
                    .unwrap(),
                "both emitters must honor the same explicit boundary"
            );
        }
    }
}

fn tight_exact_options() -> PdfOptions {
    let mut options = small_options();
    options.strict_pagination = true;
    options.theme.page.size.height_pt = 120.0;
    options
}

#[test]
fn exact_heading_keeps_end_at_quote_and_list_item_boundaries() {
    // The heading and three-line paragraph each fit in the 72pt body, but
    // cannot fit together. Paragraph widow/orphan minima keep all three lines.
    let mut documents = vec![
        parse_markdown("> ## ALPHA\n\nONE  \nTWO  \nTHREE"),
        parse_markdown("- ## ALPHA\n- ONE  \n  TWO  \n  THREE"),
        parse_markdown("> > ## ALPHA\n>\n> ONE  \n> TWO  \n> THREE"),
    ];
    // Equal indentation and quote depth do not make sibling quotes one scope.
    let mut sibling_quotes = parse_markdown("> ## ALPHA");
    sibling_quotes
        .blocks
        .extend(parse_markdown("> ONE  \n> TWO  \n> THREE").blocks);
    documents.push(sibling_quotes);

    let options = tight_exact_options();
    for document in &documents {
        let rendered = render_pdf_document_reported(document, &options, PdfEmitOptions::default())
            .expect("a trailing heading cannot capture an unrelated source container");
        assert!(rendered.pagination.page_breaks.is_exact());
        let pages = painted_pages(&rendered.bytes);
        assert_eq!(pages.len(), 2);
        assert_eq!(page_of(&pages, "ALPHA"), 0);
        for word in ["ONE", "TWO", "THREE"] {
            assert_eq!(page_of(&pages, word), 1);
        }
        assert_eq!(pages[0].rules.len(), 1);
        assert!(pages[1].rules.is_empty());
        assert_eq!(
            rendered,
            render_pdf_document_reported(document, &options, PdfEmitOptions::monolithic()).unwrap()
        );
        let best_effort = PdfOptions {
            strict_pagination: false,
            optimal_pagination: true,
            ..options.clone()
        };
        assert_eq!(
            rendered.bytes,
            render_pdf_document_reported(document, &best_effort, PdfEmitOptions::default())
                .unwrap()
                .bytes
        );
    }
}

#[test]
fn exact_heading_keeps_remain_hard_for_same_scope_and_nested_subjects() {
    let sources = [
        "## ALPHA\n\nONE  \nTWO  \nTHREE",
        "> ## ALPHA\n>\n> ONE  \n> TWO  \n> THREE",
        "- ## ALPHA\n\n  ONE  \n  TWO  \n  THREE",
        "## ALPHA\n\n> ONE  \n> TWO  \n> THREE",
        "> ## ALPHA\n>\n> > ONE  \n> > TWO  \n> > THREE",
        "- ## ALPHA\n\n  - ONE  \n    TWO  \n    THREE",
    ];
    for source in sources {
        let options = tight_exact_options();
        let error = render_pdf(source, &options)
            .expect_err("an impossible heading/subject group must retain its strict refusal");
        assert_eq!(error.code(), "pagination_infeasible", "{source}");
        let mut roomy = options;
        roomy.theme.page.size.height_pt = 300.0;
        let pages = painted_pages(&render_pdf(source, &roomy).unwrap());
        assert_eq!(pages.len(), 1);
        for word in ["ALPHA", "ONE", "TWO", "THREE"] {
            assert_eq!(page_of(&pages, word), 0);
        }
    }

    // A final heading has no subject to keep, but retains its complete title
    // and underline under the same strict policy.
    let pages = painted_pages(&render_pdf("## ALPHA", &tight_exact_options()).unwrap());
    assert_eq!(pages.len(), 1);
    assert_eq!(page_of(&pages, "ALPHA"), 0);
    assert_eq!(pages[0].rules.len(), 1);
}

#[test]
fn generated_notes_start_a_new_section_but_keep_the_first_note() {
    let source = "## ALPHA\n\n[^n]: ONE  \n    TWO  \n    THREE";
    let document = parse_markdown(source);
    for grid in [None, Some(BaselineGrid::from_points(1.0).unwrap())] {
        let mut options = tight_exact_options();
        // Notes + its indivisible three-line paragraph fit in 120pt; adding
        // the preceding source heading and section spacing does not.
        options.theme.page.size.height_pt = 168.0;
        options.theme.page.baseline_grid = grid;
        for strict in [false, true] {
            options.strict_pagination = strict;
            options.optimal_pagination = !strict;
            let rendered =
                render_pdf_document_reported(&document, &options, PdfEmitOptions::default())
                    .expect("a generated Notes section must not bind the preceding heading");
            assert!(rendered.pagination.page_breaks.is_exact());
            let pages = painted_pages(&rendered.bytes);
            assert_eq!(pages.len(), 2);
            assert_eq!(page_of(&pages, "ALPHA"), 0);
            for word in ["Notes", "ONE", "TWO", "THREE"] {
                assert_eq!(page_of(&pages, word), 1);
            }
            assert_eq!(pages[0].rules.len(), 1);
            assert_eq!(pages[1].rules.len(), 1);
            assert_eq!(
                rendered,
                render_pdf_document_reported(&document, &options, PdfEmitOptions::monolithic())
                    .unwrap()
            );
        }

        options.strict_pagination = true;
        options.optimal_pagination = false;
        let authored = "## ALPHA\n\n## Notes\n\nONE  \nTWO  \nTHREE";
        assert_eq!(
            render_pdf(authored, &options).unwrap_err().code(),
            "pagination_infeasible",
            "an authored title named Notes must retain its ordinary heading keeps"
        );

        options.theme.page.size.height_pt = 120.0;
        assert_eq!(
            render_pdf(source, &options).unwrap_err().code(),
            "pagination_infeasible",
            "the generated Notes heading must still keep its first complete note fragment"
        );
    }
}

#[test]
fn impossible_heading_figure_keeps_recover_measured_pages_and_report_the_relaxation() {
    use franken_markdown::{
        PdfPaginationFailure, PdfPaginationStrategy, RenderError, RenderWarning,
        render_pdf_reported, render_warnings,
    };

    for grid in [None, Some(BaselineGrid::from_points(1.0).unwrap())] {
        for with_note in [false, true] {
            let mut options = small_options();
            options.optimal_pagination = true;
            options.theme.page.baseline_grid = grid;
            // The 180pt artwork plus its gap fits the 202pt body alone, while
            // its two complete headings cannot join it. Figure fitting must
            // retain its natural size, independently of flowchart layering.
            options.image_assets.push(PdfImageAsset::new(
                "tall.svg",
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="240" viewBox="0 0 80 240"><rect width="80" height="240" fill="#eee"/></svg>"##.to_vec(),
            ));
            let body = (0..10)
                .map(|index| format!("BODY{index:02}"))
                .collect::<Vec<_>>()
                .join("  \n");
            let source = format!(
                "# ALPHA{}\n\n## BETA\n\n![Tall figure](tall.svg)\n\n{body}\n{}",
                if with_note { "[^n]" } else { "" },
                if with_note { "\n[^n]: FOOTNOTE\n" } else { "" },
            );
            let doc = parse_markdown(&source);
            let rendered = render_pdf_reported(&source, &options).unwrap();
            assert_eq!(
                rendered.pagination.page_breaks.strategy,
                PdfPaginationStrategy::RelaxedHeight
            );
            assert!(!rendered.pagination.page_breaks.is_exact());
            let reason = rendered.pagination.page_breaks.fallback.clone().unwrap();
            assert!(matches!(
                reason,
                PdfPaginationFailure::Planner(
                    franken_markdown::pagination::height::HeightPaginationError::NoFeasibleLayout { .. }
                )
            ));
            let pages = painted_pages(&rendered.bytes);
            let heading_page = page_of(&pages, "ALPHA");
            assert_eq!(page_of(&pages, "BETA"), heading_page);
            assert_eq!(pages[heading_page].rules.len(), 2 + usize::from(with_note));
            let figures: Vec<_> = pages
                .iter()
                .enumerate()
                .flat_map(|(page, content)| {
                    content
                        .figure_transforms
                        .iter()
                        .map(move |matrix| (page, matrix))
                })
                .collect();
            assert_eq!(figures.len(), 1);
            let (figure_page, matrix) = figures[0];
            assert_eq!(figure_page, heading_page + 1);
            assert!((matrix[0] - 0.75).abs() < 0.001);
            assert!((matrix[3] + 0.75).abs() < 0.001);
            assert!(matrix[5] <= 226.001 && matrix[5] - 180.0 >= 23.999);
            for index in 0..10 {
                assert!(page_of(&pages, &format!("BODY{index:02}")) > figure_page);
            }
            for page in &pages {
                let lines = page.text.matches("BODY").count();
                assert!(lines == 0 || lines >= 2, "hard widow/orphan rules survive");
            }
            if with_note {
                assert_eq!(page_of(&pages, "FOOTNOTE"), heading_page);
            }

            let warning = render_warnings(&doc, &options)
                .into_iter()
                .find(|warning| matches!(warning, RenderWarning::PaginationFallback { .. }))
                .unwrap();
            assert_eq!(warning.code(), "pagination_infeasible");
            assert!(warning.message().contains("relaxed_height"));
            assert!(
                warning
                    .message()
                    .contains("hard widow/orphan rules were preserved")
            );
            let verified = franken_markdown::verify::verify_pdf_result(&doc, &options).unwrap();
            assert_eq!(verified.page_count, pages.len());
            assert!(verified.findings.iter().any(|finding| {
                finding.code == warning.code() && finding.detail == warning.message()
            }));
            assert_eq!(
                rendered,
                render_pdf_document_reported(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
            );
            assert_eq!(rendered.bytes, render_pdf(&source, &options).unwrap());

            options.strict_pagination = true;
            assert!(matches!(
                render_pdf(&source, &options),
                Err(RenderError::Pagination(actual)) if actual == reason
            ));
        }
    }
}

#[test]
fn continued_footnotes_retain_measured_heading_recovery_and_every_note_fragment() {
    use franken_markdown::{PdfPaginationStrategy, RenderError, render_pdf_reported};

    let body = (0..10)
        .map(|index| format!("BODY{index:02}"))
        .collect::<Vec<_>>()
        .join("  \n");
    let note = (0..16)
        .map(|index| format!("NOTE{index:02}"))
        .collect::<Vec<_>>()
        .join("  \n    ");
    let source =
        format!("# ALPHA[^n]\n\n## BETA\n\n![Tall figure](tall.svg)\n\n{body}\n\n[^n]: {note}\n");
    let doc = parse_markdown(&source);
    for grid in [None, Some(BaselineGrid::from_points(1.0).unwrap())] {
        let mut options = small_options();
        options.optimal_pagination = true;
        options.split_footnotes = true;
        options.theme.page.baseline_grid = grid;
        options.image_assets.push(PdfImageAsset::new(
            "tall.svg",
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="240" viewBox="0 0 80 240"><rect width="80" height="240" fill="#eee"/></svg>"##.to_vec(),
        ));
        let rendered = render_pdf_reported(&source, &options).unwrap();
        assert_eq!(
            rendered.pagination.page_breaks.strategy,
            PdfPaginationStrategy::RelaxedHeight,
            "an impossible body keep must not discard the continued-note planner"
        );
        assert!(!rendered.pagination.page_breaks.is_exact());
        let reason = rendered.pagination.page_breaks.fallback.clone().unwrap();
        let pages = painted_pages(&rendered.bytes);
        assert_eq!(page_of(&pages, "ALPHA"), 0);
        assert_eq!(page_of(&pages, "BETA"), 0);
        assert_eq!(
            page_of(&pages, "NOTE00"),
            0,
            "first citation keeps its note"
        );
        let figures: Vec<_> = pages
            .iter()
            .enumerate()
            .flat_map(|(page, content)| {
                content
                    .figure_transforms
                    .iter()
                    .map(move |matrix| (page, matrix))
            })
            .collect();
        assert_eq!(figures.len(), 1);
        let (figure_page, matrix) = figures[0];
        assert_eq!(figure_page, 1);
        assert!((matrix[0] - 0.75).abs() < 0.001);
        assert!((matrix[3] + 0.75).abs() < 0.001);
        assert!(matrix[5] <= 226.001 && matrix[5] - 180.0 >= 23.999);
        let complete = pages
            .iter()
            .map(|page| page.text.as_str())
            .collect::<String>();
        for (prefix, count) in [("BODY", 10), ("NOTE", 16)] {
            let mut previous = 0;
            let mut previous_offset = None;
            for index in 0..count {
                let word = format!("{prefix}{index:02}");
                let page = page_of(&pages, &word);
                assert_eq!(pages[page].text.matches(&word).count(), 1);
                assert!(page >= previous, "{prefix} source order must survive");
                previous = page;
                let offset = complete.find(&word).unwrap();
                assert!(previous_offset.is_none_or(|previous| offset > previous));
                previous_offset = Some(offset);
            }
            for page in &pages {
                let rows = page.text.matches(prefix).count();
                assert!(
                    rows == 0 || rows >= 2,
                    "{prefix} widow/orphan minima: {}",
                    page.text
                );
            }
        }
        assert!(page_of(&pages, "NOTE15") > 0, "the note actually continues");
        assert!(!pages.iter().any(|page| page.text.contains("Notes")));
        assert_eq!(
            rendered,
            render_pdf_document_reported(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
        );
        assert_eq!(rendered.bytes, render_pdf(&source, &options).unwrap());
        options.strict_pagination = true;
        assert!(matches!(
            render_pdf(&source, &options),
            Err(RenderError::Pagination(actual)) if actual == reason
        ));
    }
}

#[test]
fn first_citation_reservation_recovers_a_keep_that_fits_without_notes() {
    use franken_markdown::{PdfPaginationStrategy, render_pdf_reported};

    let source = "# ALPHA[^n]\n\n## BETA\n\n![Figure](chart.svg)\n";
    let note = (0..24)
        .map(|i| format!("NOTE{i:02}"))
        .collect::<Vec<_>>()
        .join("  \n    ");
    let cited = format!("{source}\n[^n]: {note}\n");
    let mut options = small_options();
    // Both headings and the 90pt figure fit this body, including on the grid.
    // The note opening is the extra space that makes the original keep impossible.
    options.theme.page.size.height_pt = 265.0;
    options.split_footnotes = true;
    options.image_assets.push(PdfImageAsset::new(
        "chart.svg",
        br##"<svg width="80" height="120" viewBox="0 0 80 120"><rect width="80" height="120" fill="#eee"/></svg>"##.to_vec(),
    ));
    for grid in [None, Some(BaselineGrid::from_points(1.0).unwrap())] {
        options.theme.page.baseline_grid = grid;
        options.strict_pagination = true;
        let uncited = render_pdf_reported(&source.replace("[^n]", ""), &options).unwrap();
        assert!(uncited.pagination.page_breaks.is_exact());
        assert_eq!(painted_pages(&uncited.bytes).len(), 1);
        assert_eq!(
            render_pdf(&cited, &options).unwrap_err().code(),
            "pagination_infeasible"
        );

        options.strict_pagination = false;
        options.optimal_pagination = true;
        let recovered = render_pdf_reported(&cited, &options).unwrap();
        assert_eq!(
            recovered.pagination.page_breaks.strategy,
            PdfPaginationStrategy::RelaxedHeight
        );
        let pages = painted_pages(&recovered.bytes);
        assert_eq!(page_of(&pages, "ALPHA"), page_of(&pages, "NOTE00"));
        assert_eq!(page_of(&pages, "NOTE01"), 0);
        assert_eq!(page_of(&pages, "BETA"), 0);
        assert!(pages[0].figure_transforms.is_empty());
        assert_eq!(pages[1].figure_transforms.len(), 1);
        let mut last = 0;
        for i in 0..24 {
            let word = format!("NOTE{i:02}");
            let page = page_of(&pages, &word);
            assert!(page >= last);
            assert_eq!(pages[page].text.matches(&word).count(), 1);
            last = page;
        }
        assert!(last > 0);
        assert_eq!(
            recovered,
            render_pdf_document_reported(
                &parse_markdown(&cited),
                &options,
                PdfEmitOptions::monolithic()
            )
            .unwrap()
        );
    }
}

#[test]
fn optimal_heading_recovery_preserves_an_indivisible_three_line_paragraph() {
    use franken_markdown::PdfPaginationStrategy;

    let source = "## ALPHA\n\nONE  \nTWO  \nTHREE";
    let doc = parse_markdown(source);
    let mut options = tight_exact_options();
    assert_eq!(
        render_pdf(source, &options).unwrap_err().code(),
        "pagination_infeasible"
    );
    options.strict_pagination = false;
    options.optimal_pagination = true;
    let output = render_pdf_document_reported(&doc, &options, PdfEmitOptions::default()).unwrap();
    assert_eq!(
        output.pagination.page_breaks.strategy,
        PdfPaginationStrategy::RelaxedHeight
    );
    let pages = painted_pages(&output.bytes);
    assert_eq!(pages.len(), 2);
    assert_eq!(page_of(&pages, "ALPHA"), 0);
    for word in ["ONE", "TWO", "THREE"] {
        assert_eq!(page_of(&pages, word), 1);
    }

    options.theme.page.size.height_pt = 300.0;
    let roomy = render_pdf_document_reported(&doc, &options, PdfEmitOptions::default()).unwrap();
    assert!(roomy.pagination.page_breaks.is_exact());
    assert_eq!(painted_pages(&roomy.bytes).len(), 1);
}

#[test]
fn oversized_heading_sequences_preserve_title_rules_and_body_fragments() {
    use franken_markdown::{PdfPaginationStrategy, render_pdf_reported};

    let headings = (0..10)
        .map(|i| format!("## TITLE{i:02}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let body = (0..12)
        .map(|i| format!("BODY{i:02}"))
        .collect::<Vec<_>>()
        .join("  \n");
    for source in [headings.clone(), format!("{headings}\n\n{body}")] {
        let mut opts = small_options();
        opts.strict_pagination = true;
        assert_eq!(
            render_pdf(&source, &opts).unwrap_err().code(),
            "pagination_infeasible"
        );

        opts.strict_pagination = false;
        opts.optimal_pagination = true;
        let output = render_pdf_reported(&source, &opts).unwrap();
        assert_eq!(
            output.pagination.page_breaks.strategy,
            PdfPaginationStrategy::RelaxedHeight
        );
        let pages = painted_pages(&output.bytes);
        assert!(pages.len() > 1);
        let mut previous = 0;
        for i in 0..10 {
            let page = page_of(&pages, &format!("TITLE{i:02}"));
            assert!(page >= previous);
            previous = page;
        }
        if source.contains("BODY") {
            for i in 0..12 {
                let page = page_of(&pages, &format!("BODY{i:02}"));
                assert!(page >= previous);
                previous = page;
            }
        }
        for page in pages {
            assert_eq!(page.rules.len(), page.text.matches("TITLE").count());
            assert_ne!(page.text.matches("BODY").count(), 1);
        }
    }
}
