//! Horizontal cells use their real combined measure and logical PDF ownership.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use std::collections::BTreeMap;

use franken_markdown::{
    Align, Block, Document, Inline, PageMargins, PageSize, PdfEmitOptions, PdfOptions,
    PdfPageEmission, Table, TableColumnSpan, parse_markdown, render_pdf, render_pdf_document,
    render_pdf_emitted, safe_html,
};

fn object(pdf: &[u8], id: usize) -> &[u8] {
    let marker = format!("\n{id} 0 obj\n");
    let start = pdf
        .windows(marker.len())
        .position(|part| part == marker.as_bytes())
        .unwrap();
    &pdf[start + marker.len()..]
}

fn dictionary(object: &[u8]) -> &str {
    let end = object.iter().position(|&byte| byte == b'\n').unwrap();
    std::str::from_utf8(&object[..end]).unwrap()
}

fn number(text: &str, marker: &str) -> usize {
    text.split_once(marker)
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn stream(pdf: &[u8], id: usize) -> String {
    let object = object(pdf, id);
    let start = object
        .windows(8)
        .position(|part| part == b"\nstream\n")
        .unwrap();
    let dict = std::str::from_utf8(&object[..start]).unwrap();
    let data = &object[start + 8..start + 8 + number(dict, "/Length ")];
    let data = if dict.contains("/FlateDecode") {
        franken_markdown::zlib_decompress(data, 16 * 1024 * 1024).unwrap()
    } else {
        assert!(!dict.contains("/Filter"));
        data.to_vec()
    };
    String::from_utf8(data).unwrap()
}

struct Font {
    unicode: BTreeMap<u16, String>,
    widths: Vec<f32>,
}

fn font(pdf: &[u8], id: usize) -> Font {
    let dict = dictionary(object(pdf, id));
    let cmap = stream(pdf, number(dict, "/ToUnicode "));
    let mut unicode = BTreeMap::new();
    let mut inside = false;
    for line in cmap.lines() {
        if line.ends_with(" beginbfchar") {
            inside = true;
        } else if line == "endbfchar" {
            inside = false;
        } else if inside {
            let (cid, value) = line.split_once(' ').unwrap();
            let cid = u16::from_str_radix(cid.trim_matches(['<', '>']), 16).unwrap();
            let units: Vec<_> = value
                .trim_matches(['<', '>'])
                .as_bytes()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
                .collect();
            unicode.insert(cid, String::from_utf16(&units).unwrap());
        }
    }
    let descendant = number(dict, "/DescendantFonts [");
    let widths = dictionary(object(pdf, descendant))
        .split_once("/W [0 [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect();
    Font { unicode, widths }
}

#[derive(Debug)]
struct Run {
    page: usize,
    text: String,
    x: f32,
    y: f32,
    width: f32,
    size: f32,
}

fn runs(pdf: &[u8]) -> Vec<Run> {
    let raw = String::from_utf8_lossy(pdf);
    let mut result = Vec::new();
    for (page_index, page) in raw
        .lines()
        .filter(|line| line.contains("/Type /Page "))
        .enumerate()
    {
        let entries: Vec<_> = page
            .split_once("/Font <<")
            .unwrap()
            .1
            .split_once(">>")
            .unwrap()
            .0
            .split_whitespace()
            .collect();
        let fonts: BTreeMap<_, _> = entries
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| (entry[0], font(pdf, entry[1].parse().unwrap())))
            .collect();
        let content = stream(pdf, number(page, "/Contents "));
        let mut selected = "";
        let mut size = 0.0;
        let mut scale = 1.0;
        let mut x = 0.0;
        let mut y = 0.0;
        let mut invisible = false;
        for operation in pdf_content::operations(&content) {
            match operation.operator {
                "BT" => {
                    x = 0.0;
                    y = 0.0;
                }
                "Tf" => {
                    selected = operation.operands[0];
                    size = operation.operands[1].parse().unwrap();
                }
                "Tm" => {
                    assert_eq!(&operation.operands[..4], &["1", "0", "0", "1"]);
                    x = operation.operands[4].parse().unwrap();
                    y = operation.operands[5].parse().unwrap();
                }
                "Tz" => scale = operation.operands[0].parse::<f32>().unwrap() / 100.0,
                "Tr" => invisible = operation.operands[0] == "3",
                "TJ" | "Tj" => {
                    let font = &fonts[selected];
                    let cids = pdf_content::glyph_ids(&operation);
                    let text: String = cids.iter().map(|cid| font.unicode[cid].as_str()).collect();
                    let mut width: f32 =
                        cids.iter().map(|cid| font.widths[usize::from(*cid)]).sum();
                    for operand in &operation.operands {
                        if let Ok(adjustment) = operand.parse::<f32>() {
                            width -= adjustment;
                        }
                    }
                    width *= size * scale / 1000.0;
                    if !invisible && !text.is_empty() {
                        result.push(Run {
                            page: page_index,
                            text,
                            x,
                            y,
                            width,
                            size,
                        });
                    }
                    x += width;
                }
                _ => {}
            }
        }
    }
    assert!(!result.is_empty());
    result
}

fn options() -> PdfOptions {
    let mut options = PdfOptions::default();
    options.theme.page.size = PageSize {
        name: "table-colspan",
        width_pt: 312.0,
        height_pt: 400.0,
    };
    options.theme.page.margins = PageMargins {
        top_pt: 36.0,
        right_pt: 36.0,
        bottom_pt: 36.0,
        left_pt: 36.0,
    };
    options
}

struct Node {
    id: usize,
    parent: usize,
    tag: String,
    body: String,
}

fn nodes(pdf: &[u8]) -> Vec<Node> {
    let raw = String::from_utf8_lossy(pdf);
    let marker = " 0 obj\n<< /Type /StructElem /S /";
    raw.match_indices(marker)
        .map(|(offset, _)| {
            let id = raw[..offset]
                .split_whitespace()
                .next_back()
                .unwrap()
                .parse()
                .unwrap();
            let body = raw[offset + marker.len()..]
                .split_once("\nendobj")
                .unwrap()
                .0;
            Node {
                id,
                parent: number(body, " /P "),
                tag: body.split_whitespace().next().unwrap().to_owned(),
                body: body.to_owned(),
            }
        })
        .collect()
}

fn children<'a>(nodes: &'a [Node], parent: &Node) -> Vec<&'a Node> {
    nodes.iter().filter(|node| node.parent == parent.id).collect()
}

fn header_id(node: &Node) -> &str {
    node.body
        .split_once(" /ID (")
        .unwrap()
        .1
        .split_once(')')
        .unwrap()
        .0
}

fn headers(node: &Node) -> Vec<&str> {
    node.body
        .split_once(" /Headers [ ")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .map(|id| id.trim_matches(['(', ')']))
        .collect()
}

#[test]
fn spanning_body_wraps_once_across_all_columns_with_real_font_widths() {
    let word = "o".repeat(40);
    let source = format!(
        "<table><tr><th>A</th><th>B</th><th>C</th></tr><tr><td colspan=3><a href='https://example.com/merged'>{word}</a></td></tr></table>"
    );
    let options = options();
    let pdf = render_pdf(&source, &options).unwrap();
    let paint = runs(&pdf);
    let body: Vec<_> = paint.iter().filter(|run| run.text.contains('o')).collect();
    assert_eq!(
        body.len(),
        1,
        "a word fitting the merged measure must remain whole"
    );
    let body = body[0];
    let last_header = paint.iter().find(|run| run.text == "C").unwrap();
    assert_eq!(body.text, word);
    assert!(
        body.x + body.width > last_header.x,
        "the merged cell crosses column boundaries"
    );
    assert!(body.x >= 36.0 && body.x + body.width <= 276.01);
    assert_eq!(
        body.size, 10.0,
        "shared demand must not shrink the table font"
    );
    assert_eq!(body.page, 0);
    assert!(body.y < last_header.y);
    assert!(String::from_utf8_lossy(&pdf).contains("https://example.com/merged"));
    let tree = nodes(&pdf);
    let cells: Vec<_> = tree.iter().filter(|node| node.tag == "TD").collect();
    assert_eq!(cells.len(), 1);
    assert!(cells[0].body.contains("/ColSpan 3"));
    assert_eq!(headers(cells[0]).len(), 3);
    assert_eq!(
        pdf,
        render_pdf_emitted(
            &source,
            &options,
            PdfEmitOptions {
                emission: PdfPageEmission::Monolithic,
                ..PdfEmitOptions::default()
            }
        )
        .unwrap()
    );
}

#[test]
fn spanning_headers_and_body_cells_reference_only_real_header_origins() {
    let source = "<table><tr><th colspan=2>Combined</th><th>Separate</th></tr><tr><td>First</td><td>Second</td><td>Third</td></tr><tr><td colspan=3>All columns</td></tr><tr><td colspan=2></td><td>After empty span</td></tr></table>";
    let pdf = render_pdf(source, &options()).unwrap();
    let tree = nodes(&pdf);
    let table = tree.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&tree, table);
    assert_eq!(rows.len(), 4);
    let head = children(&tree, rows[0]);
    assert_eq!(head.len(), 2);
    assert!(head.iter().all(|node| node.tag == "TH"));
    assert!(head[0].body.contains("/Scope /Column /ColSpan 2"));
    let first = header_id(head[0]);
    let last = header_id(head[1]);
    let ordinary = children(&tree, rows[1]);
    assert_eq!(ordinary.len(), 3);
    assert_eq!(headers(ordinary[0]), vec![first]);
    assert_eq!(headers(ordinary[1]), vec![first]);
    assert_eq!(headers(ordinary[2]), vec![last]);
    let merged = children(&tree, rows[2]);
    assert_eq!(merged.len(), 1);
    assert!(merged[0].body.contains("/ColSpan 3"));
    assert_eq!(headers(merged[0]), vec![first, last]);
    let empty = children(&tree, rows[3]);
    assert_eq!(empty.len(), 2);
    assert!(empty[0].body.contains("/ColSpan 2"));
    assert_eq!(headers(empty[0]), vec![first]);
    let raw = String::from_utf8_lossy(&pdf);
    for header in head {
        assert!(
            raw.contains(&format!("({}) {} 0 R", header_id(header), header.id)),
            "every associated header must appear in the ID tree"
        );
    }
}

#[test]
fn repeated_headers_and_wrapped_cells_keep_single_logical_spanning_owners() {
    let source = format!(
        "<table><tr><th colspan=2>Repeated group</th><th>Tail</th></tr><tr><td colspan=3>{}</td></tr></table>",
        "shared text ".repeat(80)
    );
    let mut options = options();
    options.theme.page.size.height_pt = 180.0;
    let pdf = render_pdf(&source, &options).unwrap();
    let paint = runs(&pdf);
    assert!(paint.iter().map(|run| run.page).max().unwrap() > 0);
    assert!(
        paint
            .iter()
            .filter(|run| run.text == "Repeated group")
            .count()
            > 1
    );
    let tree = nodes(&pdf);
    assert_eq!(tree.iter().filter(|node| node.tag == "TH").count(), 2);
    assert_eq!(tree.iter().filter(|node| node.tag == "TD").count(), 1);
    assert_eq!(
        paint
            .iter()
            .map(|run| run.text.matches("shared").count())
            .sum::<usize>(),
        80
    );
}

#[test]
fn horizontal_panels_and_invalid_metadata_keep_the_rectangular_output() {
    let table = Table {
        align: vec![Align::Left; 12],
        head: (0..12)
            .map(|column| vec![Inline::Text(format!("H{column}"))])
            .collect(),
        rows: vec![
            (0..12)
                .map(|column| {
                    if column == 1 {
                        Vec::new()
                    } else {
                        vec![Inline::Text(format!("B{column}"))]
                    }
                })
                .collect(),
        ],
        col_spans: vec![TableColumnSpan {
            row: 1,
            column: 0,
            span: 2,
        }],
    };
    let mut doc = Document {
        blocks: vec![Block::Table(table)],
    };
    let options = options();
    let panelled = render_pdf_document(&doc, &options).unwrap();
    assert!(
        franken_markdown::pdf::render_warnings(&doc, &options)
            .iter()
            .any(|warning| warning.code() == "table_span_fallback")
    );
    assert!(!String::from_utf8_lossy(&panelled).contains("/ColSpan"));
    let Block::Table(table) = &mut doc.blocks[0] else {
        panic!("table")
    };
    table.col_spans.clear();
    assert_eq!(
        panelled,
        render_pdf_document(&doc, &options).unwrap()
    );

    let mut invalid = safe_html::lower(&parse_markdown("<table><tr><th>A</th><th>B</th></tr><tr><td colspan=2>Span</td></tr></table>")).into_owned();
    let Block::Table(table) = &mut invalid.blocks[0] else {
        panic!("table")
    };
    table.col_spans[0].span = 3;
    let rectangular = render_pdf_document(&invalid, &options).unwrap();
    let Block::Table(table) = &mut invalid.blocks[0] else {
        panic!("table")
    };
    table.col_spans.clear();
    assert_eq!(
        rectangular,
        render_pdf_document(&invalid, &options).unwrap()
    );
}

#[test]
fn cached_tables_keep_distinct_rectangular_and_merged_layouts() {
    let mut doc = safe_html::lower(&parse_markdown("<table><tr><th>A</th><th>B</th></tr><tr><td colspan=2>One merged cell</td></tr></table>")).into_owned();
    let merged = doc.blocks[0].clone();
    let Block::Table(table) = &mut doc.blocks[0] else {
        panic!("table")
    };
    table.col_spans.clear();
    doc.blocks.push(merged.clone());
    doc.blocks.push(merged);
    let pdf = render_pdf_document(&doc, &options()).unwrap();
    let tree = nodes(&pdf);
    let tables: Vec<_> = tree.iter().filter(|node| node.tag == "Table").collect();
    assert_eq!(tables.len(), 3);
    let widths: Vec<_> = tables
        .iter()
        .map(|table| {
            let rows = children(&tree, table);
            children(&tree, rows[1]).len()
        })
        .collect();
    assert_eq!(widths, [2, 1, 1]);
    assert_eq!(
        tree.iter()
            .filter(|node| node.body.contains("/ColSpan 2"))
            .count(),
        2
    );
}
