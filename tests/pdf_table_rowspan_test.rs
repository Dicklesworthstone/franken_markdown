//! Decode emitted PDF paint and structure for cells spanning multiple source rows.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use std::collections::{BTreeMap, BTreeSet};

use franken_markdown::{
    Align, Block, Document, Inline, PageMargins, PageSize, PdfEmitOptions, PdfImageAsset,
    PdfOptions, Table, TableColumnSpan, TableRowSpan, render_pdf, render_pdf_document,
    render_pdf_document_emitted, render_pdf_emitted,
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
    page_object: usize,
    mcid: Option<usize>,
    text: String,
    x: f32,
    y: f32,
    width: f32,
    size: f32,
}

fn runs(pdf: &[u8]) -> Vec<Run> {
    let raw = String::from_utf8_lossy(pdf);
    let mut result = Vec::new();
    for (page_index, (offset, _)) in raw.match_indices(" 0 obj\n<< /Type /Page ").enumerate() {
        let page_object = raw[..offset]
            .split_whitespace()
            .next_back()
            .unwrap()
            .parse()
            .unwrap();
        let page = raw[offset..]
            .split_once('\n')
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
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
        let mut scopes: Vec<(Option<usize>, bool)> = Vec::new();
        for operation in pdf_content::operations(&content) {
            match operation.operator {
                "BDC" => {
                    let mcid = operation
                        .operands
                        .iter()
                        .position(|value| *value == "/MCID")
                        .map(|index| operation.operands[index + 1].parse().unwrap());
                    scopes.push((mcid, operation.operands.first() == Some(&"/Artifact")));
                }
                "BMC" => scopes.push((None, operation.operands.first() == Some(&"/Artifact"))),
                "EMC" => {
                    scopes.pop().expect("balanced marked content");
                }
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
                            page_object,
                            mcid: scopes
                                .iter()
                                .rev()
                                .take_while(|(_, artifact)| !artifact)
                                .find_map(|(mcid, _)| *mcid),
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
        assert!(scopes.is_empty());
    }
    assert!(!result.is_empty());
    result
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
    let Some((_, children)) = parent.body.split_once(" /K [ ") else {
        // Empty physical rows intentionally have no child array in the PDF.
        return Vec::new();
    };
    let body = children.split_once(']').unwrap().0;
    let tokens: Vec<_> = body.split_whitespace().collect();
    assert_eq!(tokens.len() % 3, 0);
    tokens
        .as_chunks::<3>()
        .0
        .iter()
        .map(|reference| {
            assert_eq!(&reference[1..], ["0", "R"]);
            let id: usize = reference[0].parse().unwrap();
            let child = nodes.iter().find(|node| node.id == id).unwrap();
            assert_eq!(child.parent, parent.id);
            child
        })
        .collect()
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

fn options() -> PdfOptions {
    let mut options = PdfOptions::default();
    options.theme.page.size = PageSize {
        name: "table-rowspan",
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

fn text(value: &str) -> Vec<Inline> {
    vec![Inline::Text(value.to_owned())]
}

fn document(table: Table) -> Document {
    Document {
        blocks: vec![Block::Table(table)],
    }
}

fn node_by_id(elements: &[Node], id: usize) -> &Node {
    elements.iter().find(|node| node.id == id).unwrap()
}

fn cell_ancestor<'a>(elements: &'a [Node], mut node: &'a Node) -> &'a Node {
    while !matches!(node.tag.as_str(), "TH" | "TD") {
        node = node_by_id(elements, node.parent);
    }
    node
}

fn content_owners(elements: &[Node]) -> BTreeMap<(usize, usize), usize> {
    let mut owners = BTreeMap::new();
    for node in elements {
        for tail in node.body.split("/Type /MCR /Pg ").skip(1) {
            let page = tail.split_whitespace().next().unwrap().parse().unwrap();
            let mcid = number(tail, " /MCID ");
            assert!(owners.insert((page, mcid), node.id).is_none());
        }
    }
    owners
}

fn painted_cell<'a>(
    elements: &'a [Node],
    owners: &BTreeMap<(usize, usize), usize>,
    run: &Run,
) -> &'a Node {
    let id = owners[&(
        run.page_object,
        run.mcid.expect("source glyph must be tagged"),
    )];
    cell_ancestor(elements, node_by_id(elements, id))
}

fn assert_bounds(paint: &[Run], options: &PdfOptions) {
    let page = options.theme.page;
    for run in paint {
        assert!(run.x.is_finite() && run.y.is_finite() && run.width.is_finite());
        assert!(run.x >= page.margins.left_pt - 0.02, "{run:?}");
        assert!(
            run.x + run.width <= page.size.width_pt - page.margins.right_pt + 0.02,
            "{run:?}"
        );
        assert!(run.y >= page.margins.bottom_pt - 0.02, "{run:?}");
        assert!(
            run.y <= page.size.height_pt - page.margins.top_pt + 0.02,
            "{run:?}"
        );
        assert!(run.size > 0.0);
    }
}

fn array_numbers(body: &str, name: &str) -> Vec<f32> {
    body.split_once(name)
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect()
}

fn assert_box_inside(body: &str, name: &str, options: &PdfOptions) {
    let rect = array_numbers(body, name);
    assert_eq!(rect.len(), 4);
    assert!(rect.iter().all(|value| value.is_finite()));
    assert!(rect[0] < rect[2] && rect[1] < rect[3], "{rect:?}");
    let page = options.theme.page;
    assert!(rect[0] >= page.margins.left_pt - 0.02, "{rect:?}");
    assert!(
        rect[2] <= page.size.width_pt - page.margins.right_pt + 0.02,
        "{rect:?}"
    );
    assert!(rect[1] >= page.margins.bottom_pt - 0.02, "{rect:?}");
    assert!(
        rect[3] <= page.size.height_pt - page.margins.top_pt + 0.02,
        "{rect:?}"
    );
}

fn span_source(lines: usize) -> String {
    let content = (0..lines)
        .map(|index| format!("V{index:03}"))
        .collect::<Vec<_>>()
        .join("<br>");
    format!(
        "<table><tr><th>Hone</th><th>Htwo</th><th>Hthree</th></tr>\
         <tr><td rowspan=3 colspan=2>{content}</td><td>Rone</td></tr>\
         <tr><td>Rtwo</td></tr><tr><td>Rthree</td></tr></table>"
    )
}

#[test]
fn spanning_content_shares_height_with_following_rows_and_has_one_logical_owner() {
    let source = span_source(12);
    let options = options();
    let pdf = render_pdf(&source, &options).unwrap();
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    assert!(paint.iter().all(|run| run.page == 0));
    let run = |text: &str| paint.iter().find(|run| run.text == text).unwrap();
    // An unmerged first-row projection puts Rtwo/Rthree below every V line.
    // Real row sharing starts those physical rows while the merged cell continues.
    assert!(run("V000").y > run("Rtwo").y);
    assert!(run("Rtwo").y > run("Rthree").y);
    assert!(run("Rthree").y > run("V011").y);
    assert_eq!(run("Rone").x, run("Rtwo").x);
    assert_eq!(run("Rtwo").x, run("Rthree").x);
    let elements = nodes(&pdf);
    let table = elements.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&elements, table);
    assert_eq!(rows.len(), 4);
    let head = children(&elements, rows[0]);
    let first = children(&elements, rows[1]);
    assert_eq!(first.len(), 2);
    assert!(first[0].body.contains("/RowSpan 3"));
    assert!(first[0].body.contains("/ColSpan 2"));
    assert_eq!(headers(first[0]), [header_id(head[0]), header_id(head[1])]);
    assert_eq!(children(&elements, rows[2]).len(), 1);
    assert_eq!(children(&elements, rows[3]).len(), 1);
    let owners = content_owners(&elements);
    for index in 0..12 {
        let label = format!("V{index:03}");
        let actual: Vec<_> = paint.iter().filter(|run| run.text == label).collect();
        assert_eq!(actual.len(), 1, "{label}");
        assert_eq!(painted_cell(&elements, &owners, actual[0]).id, first[0].id);
        assert_eq!(actual[0].size, 10.0);
    }
    assert_eq!(pdf, render_pdf(&source, &options).unwrap());
    assert_eq!(
        pdf,
        render_pdf_emitted(&source, &options, PdfEmitOptions::monolithic()).unwrap()
    );
}

#[test]
fn a_cell_continued_across_pages_keeps_rowspan_marks_and_source_once() {
    let source = span_source(75);
    let mut options = options();
    options.theme.page.size.height_pt = 180.0;
    let pdf = render_pdf(&source, &options).unwrap();
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    assert!(paint.iter().map(|run| run.page).max().unwrap() > 1);
    assert!(paint.iter().filter(|run| run.text == "Hone").count() > 1);
    let elements = nodes(&pdf);
    let table = elements.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&elements, table);
    assert_eq!(rows.len(), 4);
    assert_eq!(elements.iter().filter(|node| node.tag == "TH").count(), 3);
    let merged = children(&elements, rows[1])[0];
    assert!(merged.body.contains("/RowSpan 3"));
    assert!(merged.body.contains("/ColSpan 2"));
    let pages: BTreeSet<_> = merged
        .body
        .split("/Type /MCR /Pg ")
        .skip(1)
        .map(|tail| tail.split_whitespace().next().unwrap())
        .collect();
    assert!(pages.len() > 1);
    let owners = content_owners(&elements);
    for index in 0..75 {
        let label = format!("V{index:03}");
        let actual: Vec<_> = paint.iter().filter(|run| run.text == label).collect();
        assert_eq!(actual.len(), 1, "{label}");
        assert_eq!(painted_cell(&elements, &owners, actual[0]).id, merged.id);
    }
    for label in ["Rone", "Rtwo", "Rthree"] {
        assert_eq!(paint.iter().filter(|run| run.text == label).count(), 1);
    }
    assert_eq!(
        pdf,
        render_pdf_emitted(&source, &options, PdfEmitOptions::monolithic()).unwrap()
    );
}

#[test]
fn a_header_spanning_into_body_rows_is_not_repeated_as_an_independent_header() {
    let header = (0..24)
        .map(|index| format!("H{index:03}"))
        .collect::<Vec<_>>()
        .join("<br>");
    let body = (0..36)
        .map(|index| format!("D{index:03}"))
        .collect::<Vec<_>>()
        .join("<br>");
    let source = format!(
        "<table><tr><th rowspan=2>{header}</th><th>Onlyonce</th></tr>\
         <tr><td>{body}</td></tr></table>"
    );
    let mut options = options();
    options.theme.page.size.height_pt = 180.0;
    let pdf = render_pdf(&source, &options).unwrap();
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    assert!(paint.iter().any(|run| run.page > 0));
    assert_eq!(paint.iter().filter(|run| run.text == "Onlyonce").count(), 1);
    let elements = nodes(&pdf);
    let table = elements.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&elements, table);
    assert_eq!(rows.len(), 2);
    let head = children(&elements, rows[0]);
    assert_eq!(head.len(), 2);
    assert!(head[0].body.contains("/RowSpan 2"));
    assert_eq!(children(&elements, rows[1]).len(), 1);
    let owners = content_owners(&elements);
    for index in 0..24 {
        let label = format!("H{index:03}");
        let actual: Vec<_> = paint.iter().filter(|run| run.text == label).collect();
        assert_eq!(actual.len(), 1, "{label}");
        assert_eq!(painted_cell(&elements, &owners, actual[0]).id, head[0].id);
    }
    for index in 0..36 {
        let label = format!("D{index:03}");
        assert_eq!(
            paint.iter().filter(|run| run.text == label).count(),
            1,
            "{label}"
        );
    }
}

fn covered_table(content: Vec<Inline>) -> Table {
    Table {
        head: vec![text("A"), text("B")],
        rows: vec![
            vec![content, vec![]],
            vec![vec![], vec![]],
            vec![vec![], vec![]],
            vec![text("TailA"), text("TailB")],
        ],
        col_spans: vec![TableColumnSpan {
            row: 1,
            column: 0,
            span: 2,
        }],
        row_spans: vec![TableRowSpan {
            row: 1,
            column: 0,
            span: 3,
        }],
        ..Table::default()
    }
}

#[test]
fn wholly_covered_physical_rows_and_empty_origins_remain_in_the_tagged_table() {
    for content in [text("Only"), Vec::new()] {
        let pdf =
            render_pdf_document(&document(covered_table(content.clone())), &options()).unwrap();
        let elements = nodes(&pdf);
        let table = elements.iter().find(|node| node.tag == "Table").unwrap();
        let rows = children(&elements, table);
        assert_eq!(
            rows.len(),
            5,
            "RowSpan counts physical source rows, including empty ones"
        );
        let first = children(&elements, rows[1]);
        assert_eq!(first.len(), 1);
        assert!(first[0].body.contains("/RowSpan 3"));
        assert!(first[0].body.contains("/ColSpan 2"));
        assert!(children(&elements, rows[2]).is_empty());
        assert!(children(&elements, rows[3]).is_empty());
        assert_eq!(children(&elements, rows[4]).len(), 2);
        let paint = runs(&pdf);
        assert_eq!(
            paint.iter().filter(|run| run.text == "Only").count(),
            usize::from(!content.is_empty())
        );
        assert_eq!(paint.iter().filter(|run| run.text == "TailA").count(), 1);
    }
}

#[test]
fn tall_images_formulas_and_link_annotations_stay_with_their_original_spanning_cell() {
    let mut content = vec![Inline::Text("Begin".into()), Inline::HardBreak];
    content.push(Inline::Image {
        dest: "tall.svg".into(),
        title: None,
        alt: "Tall evidence".into(),
    });
    content.push(Inline::Math("\\frac{x^2}{y_1}".into()));
    content.push(Inline::HardBreak);
    content.extend(text("Finished"));
    let link = |content| Inline::Link {
        dest: "https://example.com/evidence".into(),
        title: None,
        content,
    };
    let table = Table {
        head: vec![text("Evidence"), text("Details"), text("Step")],
        rows: vec![
            vec![vec![link(content)], vec![], text("Rone")],
            vec![vec![], vec![], text("Rtwo")],
            vec![vec![], vec![], vec![link(text("Rthree"))]],
        ],
        col_spans: vec![TableColumnSpan {
            row: 1,
            column: 0,
            span: 2,
        }],
        row_spans: vec![TableRowSpan {
            row: 1,
            column: 0,
            span: 3,
        }],
        ..Table::default()
    };
    let doc = document(table);
    let mut options = options();
    options.image_assets = vec![PdfImageAsset::new(
        "tall.svg",
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="64"><rect width="24" height="64" fill="#007ec6"/></svg>"##.to_vec(),
    )];
    let pdf = render_pdf_document(&doc, &options).unwrap();
    let elements = nodes(&pdf);
    let table = elements.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&elements, table);
    let merged = children(&elements, rows[1])[0];
    assert!(merged.body.contains("/RowSpan 3"));
    let figures: Vec<_> = elements
        .iter()
        .filter(|node| node.tag == "Figure")
        .collect();
    let formulas: Vec<_> = elements
        .iter()
        .filter(|node| node.tag == "Formula")
        .collect();
    assert_eq!(figures.len(), 1);
    assert_eq!(formulas.len(), 1);
    assert!(figures[0].body.contains("/Alt (Tall evidence)"));
    for node in [figures[0], formulas[0]] {
        assert_eq!(cell_ancestor(&elements, node).id, merged.id);
        assert_eq!(node_by_id(&elements, node.parent).tag, "Link");
        assert_box_inside(&node.body, "/BBox [", &options);
    }
    let links: Vec<_> = elements.iter().filter(|node| node.tag == "Link").collect();
    assert_eq!(
        links.len(),
        2,
        "same-target links in distinct cells retain separate ownership"
    );
    let mut annotations = BTreeSet::new();
    for link in links {
        assert!(link.body.contains("/Type /OBJR"));
        let cell = cell_ancestor(&elements, link);
        assert!(cell.id == merged.id || cell.id == children(&elements, rows[3])[0].id);
        for tail in link.body.split("/Type /OBJR /Pg ").skip(1) {
            let id = number(tail, " /Obj ");
            assert!(annotations.insert(id));
            let dictionary = dictionary(object(&pdf, id));
            assert!(dictionary.contains("/URI (https://example.com/evidence)"));
            assert_box_inside(dictionary, "/Rect [", &options);
        }
    }
    assert_eq!(
        annotations.len(),
        String::from_utf8_lossy(&pdf)
            .matches("/Subtype /Link")
            .count()
    );
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    let owners = content_owners(&elements);
    for value in ["Begin", "Finished"] {
        let actual: Vec<_> = paint.iter().filter(|run| run.text == value).collect();
        assert_eq!(actual.len(), 1);
        assert_eq!(painted_cell(&elements, &owners, actual[0]).id, merged.id);
    }
    assert_eq!(
        pdf,
        render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
    );
}

#[test]
fn invalid_vertical_geometry_uses_rectangular_output_without_losing_covered_text() {
    let mut table = covered_table(text("Origin"));
    table.rows[1][1] = text("Mustsurvive");
    let mut invalid = document(table);
    let options = options();
    let pdf = render_pdf_document(&invalid, &options).unwrap();
    assert!(!String::from_utf8_lossy(&pdf).contains("/RowSpan"));
    assert!(!String::from_utf8_lossy(&pdf).contains("/ColSpan"));
    assert_eq!(
        runs(&pdf)
            .iter()
            .filter(|run| run.text == "Mustsurvive")
            .count(),
        1
    );
    let Block::Table(table) = &mut invalid.blocks[0] else {
        panic!("table expected")
    };
    table.col_spans.clear();
    table.row_spans.clear();
    assert_eq!(pdf, render_pdf_document(&invalid, &options).unwrap());
}

#[test]
fn mixed_ascent_and_descent_after_row_distribution_stay_inside_small_pages() {
    // These formulas are wrapped in distinct source rows, then meet on one
    // physical baseline when the first cell continues into the second row.
    // Fitting each source row alone does not bound their combined ink height.
    let table = Table {
        head: vec![text("Hone"), text("Htwo")],
        rows: vec![
            vec![
                vec![
                    Inline::Text("Lead".into()),
                    Inline::HardBreak,
                    Inline::Math("\\frac{\\frac{\\frac{x}{y}}{z}}{t}".into()),
                ],
                text("First"),
            ],
            vec![
                vec![],
                vec![Inline::Math(
                    "x_{\\frac{\\frac{p}{q}}{\\frac{r}{s}}}".into(),
                )],
            ],
        ],
        row_spans: vec![TableRowSpan {
            row: 1,
            column: 0,
            span: 2,
        }],
        ..Table::default()
    };
    let doc = document(table);
    let mut options = options();
    options.theme.page.size.height_pt = 160.0;
    let pdf = render_pdf_document(&doc, &options).unwrap();
    let elements = nodes(&pdf);
    let table = elements.iter().find(|node| node.tag == "Table").unwrap();
    let rows = children(&elements, table);
    let merged = children(&elements, rows[1])[0];
    let later = children(&elements, rows[2])[0];
    assert!(merged.body.contains("/RowSpan 2"));
    let formulas: Vec<_> = elements
        .iter()
        .filter(|node| node.tag == "Formula")
        .collect();
    assert_eq!(formulas.len(), 2);
    let owners: BTreeSet<_> = formulas
        .iter()
        .map(|node| cell_ancestor(&elements, node).id)
        .collect();
    assert_eq!(owners, BTreeSet::from([merged.id, later.id]));
    for formula in formulas {
        assert_box_inside(&formula.body, "/BBox [", &options);
    }
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    assert_eq!(paint.iter().filter(|run| run.text == "Lead").count(), 1);
    assert_eq!(paint.iter().filter(|run| run.text == "First").count(), 1);
    assert_eq!(
        pdf,
        render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
    );
}

fn wide_table() -> Table {
    Table {
        align: vec![Align::Left; 12],
        head: (0..12).map(|column| text(&format!("H{column}"))).collect(),
        rows: (0..2)
            .map(|row| {
                (0..12)
                    .map(|column| text(&format!("{}{column}", if row == 0 { 'B' } else { 'C' })))
                    .collect()
            })
            .collect(),
        ..Table::default()
    }
}

fn merge(table: &mut Table, column: usize, width: usize, label: &str) {
    for cells in &mut table.rows {
        for cell in &mut cells[column..column + width] {
            cell.clear();
        }
    }
    table.rows[0][column] = text(label);
    table.col_spans.push(TableColumnSpan {
        row: 1,
        column,
        span: width,
    });
    table.row_spans.push(TableRowSpan {
        row: 1,
        column,
        span: 2,
    });
}

#[test]
fn column_panels_preserve_complete_two_dimensional_cells_and_their_headers() {
    let mut table = wide_table();
    merge(&mut table, 1, 2, "Firstmerge");
    merge(&mut table, 8, 3, "Secondmerge");
    let doc = document(table);
    let mut options = options();
    options.theme.page.size.height_pt = 800.0;
    let pdf = render_pdf_document(&doc, &options).unwrap();
    let elements = nodes(&pdf);
    let tables: Vec<_> = elements.iter().filter(|node| node.tag == "Table").collect();
    assert_eq!(tables.len(), 2);
    assert!(
        franken_markdown::pdf::render_warnings(&doc, &options)
            .iter()
            .all(|warning| warning.code() != "table_span_fallback")
    );
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    let owners = content_owners(&elements);
    for (index, label, width) in [(0, "Firstmerge", 2), (1, "Secondmerge", 3)] {
        let rows = children(&elements, tables[index]);
        assert_eq!(rows.len(), 3);
        let heads = children(&elements, rows[0]);
        let cells = children(&elements, rows[1]);
        let merged = cells
            .iter()
            .find(|cell| cell.body.contains("/RowSpan 2"))
            .unwrap();
        assert!(merged.body.contains(&format!("/ColSpan {width}")));
        assert_eq!(headers(merged).len(), width);
        assert!(
            headers(merged)
                .iter()
                .all(|id| heads.iter().any(|head| header_id(head) == *id))
        );
        let actual: Vec<_> = paint.iter().filter(|run| run.text == label).collect();
        assert_eq!(actual.len(), 1, "{label}");
        assert_eq!(painted_cell(&elements, &owners, actual[0]).id, merged.id);
        assert_eq!(children(&elements, rows[2]).len(), heads.len() - width);
    }
    assert_eq!(
        pdf,
        render_pdf_document_emitted(&doc, &options, PdfEmitOptions::monolithic()).unwrap()
    );
}

#[test]
fn cut_panel_keeps_the_vertical_owner_only_where_the_body_source_origin_exists() {
    let mut table = wide_table();
    merge(&mut table, 6, 2, "Split");
    let doc = document(table);
    let mut options = options();
    options.theme.page.size.height_pt = 800.0;
    let pdf = render_pdf_document(&doc, &options).unwrap();
    let elements = nodes(&pdf);
    let tables: Vec<_> = elements.iter().filter(|node| node.tag == "Table").collect();
    assert_eq!(tables.len(), 2);
    let first_rows = children(&elements, tables[0]);
    let second_rows = children(&elements, tables[1]);
    let first_cells = children(&elements, first_rows[1]);
    let merged = first_cells
        .iter()
        .find(|cell| cell.body.contains("/RowSpan 2"))
        .unwrap();
    assert!(!merged.body.contains("/ColSpan"));
    assert!(
        children(&elements, second_rows[1])
            .iter()
            .all(|cell| !cell.body.contains("/RowSpan"))
    );
    let paint = runs(&pdf);
    assert_bounds(&paint, &options);
    let actual: Vec<_> = paint.iter().filter(|run| run.text == "Split").collect();
    assert_eq!(actual.len(), 1);
    assert_eq!(
        painted_cell(&elements, &content_owners(&elements), actual[0]).id,
        merged.id
    );
    assert_eq!(
        franken_markdown::pdf::render_warnings(&doc, &options)
            .iter()
            .filter(|warning| warning.code() == "table_span_fallback")
            .count(),
        1
    );
}

#[test]
fn cached_tables_distinguish_vertical_geometry_with_identical_source_cells() {
    let merged = covered_table(text("Shared"));
    let mut rectangular = merged.clone();
    rectangular.row_spans.clear();
    let doc = Document {
        blocks: vec![
            Block::Table(rectangular),
            Block::Table(merged.clone()),
            Block::Table(merged),
        ],
    };
    let pdf = render_pdf_document(&doc, &options()).unwrap();
    let elements = nodes(&pdf);
    let tables: Vec<_> = elements.iter().filter(|node| node.tag == "Table").collect();
    assert_eq!(tables.len(), 3);
    for (index, table) in tables.iter().enumerate() {
        let rows = children(&elements, table);
        assert_eq!(rows.len(), 5);
        assert_eq!(
            children(&elements, rows[2]).len(),
            if index == 0 { 2 } else { 0 }
        );
        assert_eq!(
            children(&elements, rows[3]).len(),
            if index == 0 { 2 } else { 0 }
        );
    }
    assert_eq!(
        elements
            .iter()
            .filter(|node| node.body.contains("/RowSpan 3"))
            .count(),
        2
    );
    assert_eq!(
        runs(&pdf).iter().filter(|run| run.text == "Shared").count(),
        3
    );
}
