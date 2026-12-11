//! HTML spans must not silently move data under unrelated column headings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/pdf_content.rs"]
mod pdf_content;

use std::collections::BTreeMap;

use franken_markdown::svg::{SvgOptions, render_svg_with_diagnostics};
use franken_markdown::{
    Align, Block, Document, HtmlOptions, Inline, PdfEmitOptions, PdfOptions, PdfPageEmission,
    Table, TableColumnSpan, TableRowSpan, parse_markdown, render_html_document,
    render_pdf_document, render_pdf_emitted, safe_html,
};

const RESULTS: &str = "<table><thead>\
    <tr><th rowspan='2'>Region</th><th colspan='2'>2026</th></tr>\
    <tr><th>Sales</th><th>Profit</th></tr></thead><tbody>\
    <tr><td rowspan='2'>East</td><td>$100</td><td>$20</td></tr>\
    <tr><td>$150</td><td><a href='https://example.com/profit'>$30</a></td></tr>\
    </tbody></table>\n";

fn text(value: &str) -> Vec<Inline> {
    if value.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(value.to_owned())]
    }
}

fn grid(rows: &[&[&str]]) -> Document {
    Document {
        blocks: vec![Block::Table(Table {
            col_spans: Vec::new(),
            row_spans: Vec::new(),
            align: vec![Align::None; rows[0].len()],
            head: rows[0].iter().map(|value| text(value)).collect(),
            rows: rows[1..]
                .iter()
                .map(|row| row.iter().map(|value| text(value)).collect())
                .collect(),
        })],
    }
}

fn with_spans(
    mut document: Document,
    columns: &[(usize, usize, usize)],
    rows: &[(usize, usize, usize)],
) -> Document {
    let Block::Table(table) = &mut document.blocks[0] else {
        unreachable!()
    };
    table.col_spans = columns
        .iter()
        .map(|&(row, column, span)| TableColumnSpan { row, column, span })
        .collect();
    table.row_spans = rows
        .iter()
        .map(|&(row, column, span)| TableRowSpan { row, column, span })
        .collect();
    document
}

fn results_grid() -> Document {
    let mut expected = with_spans(
        grid(&[
            &["Region", "2026", ""],
            &["", "Sales", "Profit"],
            &["East", "$100", "$20"],
            &["", "$150", "$30"],
        ]),
        &[(0, 1, 2)],
        &[(0, 0, 2), (2, 0, 2)],
    );
    let Block::Table(table) = &mut expected.blocks[0] else {
        unreachable!()
    };
    table.rows[2][2] = vec![Inline::Link {
        dest: "https://example.com/profit".into(),
        title: None,
        content: text("$30"),
    }];
    expected
}

fn assert_grid(source: &str, expected: Document) {
    let document = parse_markdown(source);
    let original = document.clone();
    let lowered = safe_html::lower(&document);
    assert_eq!(lowered.as_ref(), &expected);
    assert_eq!(safe_html::lower(&lowered).as_ref(), &expected);
    assert_eq!(document, original, "source AST must stay unchanged");
}

#[test]
fn spans_keep_financial_values_in_their_original_columns() {
    assert_grid(RESULTS, results_grid());
}

#[test]
fn tables_without_spans_keep_the_existing_source_order_and_empty_row_policy() {
    assert_grid(
        "<table><tfoot><tr><td>Footer first</td></tr></tfoot><tbody><tr></tr>\
         <tr><td>Body second</td></tr></tbody></table>",
        grid(&[&["Footer first"], &["Body second"]]),
    );
}

#[test]
fn zero_rowspan_ends_at_each_explicit_or_implicit_row_group() {
    assert_grid(
        "<table><thead><tr><th rowspan='0'>Head</th><th>H1</th></tr>\
         <tr><th>H2</th></tr></thead><tbody><tr><td rowspan='0'>A</td><td>A1</td></tr>\
         <tr><td>A2</td></tr></tbody><tbody><tr><td rowspan='0'>B</td><td>B1</td></tr>\
         <tr><td>B2</td></tr></tbody><tfoot><tr><td>T</td><td>T1</td></tr></tfoot>\
         <tr><td rowspan='0'>Direct</td><td>D1</td></tr><tr><td>D2</td></tr></table>",
        with_spans(
            grid(&[
                &["Head", "H1"],
                &["", "H2"],
                &["A", "A1"],
                &["", "A2"],
                &["B", "B1"],
                &["", "B2"],
                &["Direct", "D1"],
                &["", "D2"],
                &["T", "T1"],
            ]),
            &[],
            &[(0, 0, 2), (2, 0, 2), (4, 0, 2), (6, 0, 2)],
        ),
    );
}

#[test]
fn omitted_cell_row_and_group_closes_preserve_span_ownership() {
    assert_grid(
        "<table><thead><tr><th rowspan=2>Group<th colspan=2>Year\
         <tr><th>Left<th>Right<tbody><tr><td rowspan=0>A<td>1<td>2\
         <tr><td>3<td>4<tbody><tr><td>B<td>5<td>6</table>",
        with_spans(
            grid(&[
                &["Group", "Year", ""],
                &["", "Left", "Right"],
                &["A", "1", "2"],
                &["", "3", "4"],
                &["B", "5", "6"],
            ]),
            &[(0, 1, 2)],
            &[(0, 0, 2), (2, 0, 2)],
        ),
    );
}

#[test]
fn unmatched_section_closes_do_not_end_the_active_zero_rowspan() {
    assert_grid(
        "<table><thead><tr><th rowspan=0>Head</th><th>One</th></tr>\
         </tbody><tr><th>Two</th></tr></thead></table>",
        with_spans(grid(&[&["Head", "One"], &["", "Two"]]), &[], &[(0, 0, 2)]),
    );
}

#[test]
fn empty_rows_covered_by_a_rowspan_are_not_removed() {
    assert_grid(
        "<table><tr><th>A</th><th>B</th></tr>\
         <tr><td rowspan=3 colspan=2>Whole</td></tr><tr></tr><tr></tr>\
         <tr><td>Last</td><td>Tail</td></tr></table>",
        with_spans(
            grid(&[
                &["A", "B"],
                &["Whole", ""],
                &["", ""],
                &["", ""],
                &["Last", "Tail"],
            ]),
            &[(1, 0, 2)],
            &[(1, 0, 3)],
        ),
    );
}

#[test]
fn nested_tables_do_not_change_the_outer_span_occupation() {
    let source = "<table><tr><th>A</th><th>B</th></tr><tr><td rowspan=2>Outer</td>\
        <td><table><tr><td colspan=2>Nested</td></tr><tr><td>X</td><td>Y</td></tr>\
        </table></td></tr><tr><td>Tail</td></tr></table>";
    let mut expected = with_spans(
        grid(&[&["A", "B"], &["Outer", ""], &["", "Tail"]]),
        &[],
        &[(1, 0, 2)],
    );
    let Block::Table(table) = &mut expected.blocks[0] else {
        unreachable!()
    };
    table.rows[0][1] = vec![
        Inline::Text("Nested | ".into()),
        Inline::HardBreak,
        Inline::Text("X | Y".into()),
    ];
    assert_grid(source, expected);
}

fn paragraph_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Text(text) => text.to_owned(),
            Inline::Strong(children) => paragraph_text(children),
            _ => panic!("unexpected fallback inline {inline:?}"),
        })
        .collect()
}

fn assert_fallback(source: &str, expected: &[&str]) {
    let source = parse_markdown(source);
    let lowered = safe_html::lower(&source);
    let rows: Vec<_> = lowered
        .blocks
        .iter()
        .map(|block| match block {
            Block::Paragraph(inlines) => paragraph_text(inlines),
            _ => panic!("invalid grid must retain source rows as paragraphs: {block:?}"),
        })
        .collect();
    assert_eq!(rows, expected);
    assert_eq!(safe_html::lower(&lowered).as_ref(), lowered.as_ref());
}

#[test]
fn overlapping_and_cross_group_spans_fall_back_without_moving_or_losing_cells() {
    assert_fallback(
        "<table><tr><th>First</th><th rowspan=2>Held</th></tr>\
         <tr><td colspan=2>Overlap</td></tr></table>",
        &["First | Held", "Overlap"],
    );
    assert_fallback(
        "<table><thead><tr><th rowspan=2>Crossed</th><th>Head</th></tr></thead>\
         <tbody><tr><td>Body</td><td>Tail</td></tr></tbody></table>",
        &["Crossed | Head", "Body | Tail"],
    );
    assert_fallback(
        "<table><tr><td rowspan=65534>Huge</td><td>Tail</td></tr></table>",
        &["Huge | Tail"],
    );
}

#[test]
fn synthesized_span_grid_budget_is_checked_before_allocating_or_filling_it() {
    let mut source = String::from("<table><tr><th colspan=1000>Heading</th></tr>");
    for _ in 0..525 {
        source.push_str("<tr><td>Value</td></tr>");
    }
    source.push_str("</table>");
    let document = parse_markdown(&source);
    let lowered = safe_html::lower(&document);
    assert_eq!(lowered.blocks.len(), 526);
    assert!(
        lowered
            .blocks
            .iter()
            .all(|block| matches!(block, Block::Paragraph(_)))
    );
    let html = render_html_document(&lowered, &HtmlOptions::default()).unwrap();
    assert_eq!(html.matches("Heading").count(), 1);
    assert_eq!(html.matches("Value").count(), 525);
}

#[test]
fn span_integer_admission_matches_sanitized_html_and_caps_values() {
    let mut expected = grid(&[&[
        "Wide", "", "Zero", "Negative", "Invalid", "Prefix", "TooLong",
    ]]);
    let Block::Table(table) = &mut expected.blocks[0] else {
        unreachable!()
    };
    table.col_spans = vec![TableColumnSpan {
        row: 0,
        column: 0,
        span: 2,
    }];
    assert_grid(
        "<table><tr><th colspan='&nbsp;2 '>Wide</th><th colspan=0>Zero</th>\
         <th colspan=-2>Negative</th><th colspan=bogus>Invalid</th>\
         <th colspan='+2tail'>Prefix</th><th colspan=9999999>TooLong</th></tr></table>",
        expected,
    );
    let source = parse_markdown("<table><tr><td colspan=999999>Bounded</td></tr></table>");
    let lowered = safe_html::lower(&source);
    let [Block::Table(table)] = lowered.blocks.as_slice() else {
        panic!("bounded colspan should fit the grid budget");
    };
    assert_eq!(table.head.len(), 1000);
    assert_eq!(
        table.col_spans,
        vec![TableColumnSpan {
            row: 0,
            column: 0,
            span: 1000
        }]
    );
    assert_eq!(table.head[0], text("Bounded"));
    assert!(table.head[1..].iter().all(Vec::is_empty));
    let html = render_html_document(
        &parse_markdown(
            "<table><tr><th colspan='&nbsp;2 '>Wide</th>\
         <th colspan='+2tail'>Prefix</th><th colspan=9999999>TooLong</th></tr></table>",
        ),
        &HtmlOptions::default(),
    )
    .unwrap();
    assert!(html.contains("colspan=\"2\""));
    assert!(!html.contains("+2tail"));
    assert!(!html.contains("9999999"));
}

#[test]
fn duplicate_attributes_use_the_first_span_retained_by_the_sanitizer() {
    assert_grid(
        "<table><tr><th colspan=bogus colspan=2 colspan=3>Header</th></tr>\
         <tr><td rowspan=-1 rowspan=0>A</td><td>First</td></tr>\
         <tr><td>Second</td></tr></table>",
        with_spans(
            grid(&[&["Header", ""], &["A", "First"], &["", "Second"]]),
            &[(0, 0, 2)],
            &[(1, 0, 2)],
        ),
    );
}

#[test]
fn sanitized_html_and_shared_projection_retain_real_spans_without_extra_cells() {
    let source = parse_markdown(RESULTS);
    let html = render_html_document(&source, &HtmlOptions::default()).unwrap();
    assert!(html.contains("rowspan=\"2\""));
    assert!(html.contains("colspan=\"2\""));
    assert_eq!(html.matches("$150").count(), 1);
    let projected =
        render_html_document(&safe_html::lower(&source), &HtmlOptions::default()).unwrap();
    assert!(projected.contains("<tr><td>$150</td><td><a href=\"https://example.com/profit\""));
    assert_eq!(projected.matches("rowspan=\"2\"").count(), 2);
    assert!(projected.contains("colspan=\"2\""));
    assert!(!projected.contains("<td></td>"));
}

fn number(dictionary: &str, marker: &str) -> usize {
    dictionary
        .split_once(marker)
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn object(pdf: &[u8], id: usize) -> &[u8] {
    let header = format!("\n{id} 0 obj\n");
    let start = pdf
        .windows(header.len())
        .position(|part| part == header.as_bytes())
        .unwrap();
    &pdf[start + header.len()..]
}

fn stream(pdf: &[u8], id: usize) -> String {
    let object = object(pdf, id);
    let start = object
        .windows(8)
        .position(|part| part == b"\nstream\n")
        .unwrap();
    let dictionary = std::str::from_utf8(&object[..start]).unwrap();
    let bytes = &object[start + 8..start + 8 + number(dictionary, "/Length ")];
    let bytes = if dictionary.contains("/FlateDecode") {
        franken_markdown::zlib_decompress(bytes, 16 << 20).unwrap()
    } else {
        assert!(!dictionary.contains("/Filter"));
        bytes.to_vec()
    };
    String::from_utf8(bytes).unwrap()
}

/// Decode the emitted font's actual ToUnicode map, not the renderer's source
/// or verification sidecar. The fixture uses ordinary, horizontal table text.
fn unicode_map(pdf: &[u8], id: usize) -> BTreeMap<u16, String> {
    let object = object(pdf, id);
    let end = object.iter().position(|&byte| byte == b'\n').unwrap();
    let dictionary = std::str::from_utf8(&object[..end]).unwrap();
    let cmap = stream(pdf, number(dictionary, "/ToUnicode "));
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
            let units: Vec<u16> = value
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
    unicode
}

fn painted_text(pdf: &[u8]) -> Vec<(String, f32)> {
    let raw = String::from_utf8_lossy(pdf);
    let mut result = Vec::new();
    for page in raw.lines().filter(|line| line.contains("/Type /Page ")) {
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
            .map(|entry| (entry[0], unicode_map(pdf, entry[1].parse().unwrap())))
            .collect();
        let content = stream(pdf, number(page, "/Contents "));
        let mut selected = "";
        let mut x = 0.0;
        for operation in pdf_content::operations(&content) {
            match operation.operator {
                "Tf" => selected = operation.operands[0],
                "Tm" => {
                    assert_eq!(&operation.operands[..4], &["1", "0", "0", "1"]);
                    x = operation.operands[4].parse().unwrap();
                }
                "TJ" | "Tj" => {
                    let unicode = &fonts[selected];
                    let text: String = pdf_content::glyph_ids(&operation)
                        .iter()
                        .map(|cid| unicode[cid].as_str())
                        .collect();
                    if !text.is_empty() {
                        result.push((text, x));
                    }
                }
                _ => {}
            }
        }
    }
    assert!(!result.is_empty());
    result
}

#[test]
fn pdf_and_svg_use_the_expected_grid_and_keep_links_and_source_once() {
    let source = parse_markdown(RESULTS);
    let expected = results_grid();
    let options = PdfOptions::default();
    let pdf = render_pdf_document(&source, &options).unwrap();
    assert_eq!(pdf, render_pdf_document(&expected, &options).unwrap());
    assert_eq!(
        pdf,
        render_pdf_emitted(
            RESULTS,
            &options,
            PdfEmitOptions {
                emission: PdfPageEmission::Monolithic,
                ..PdfEmitOptions::default()
            }
        )
        .unwrap(),
    );
    assert!(String::from_utf8_lossy(&pdf).contains("https://example.com/profit"));
    let runs = painted_text(&pdf);
    for value in [
        "Region", "2026", "Sales", "Profit", "East", "$100", "$20", "$150", "$30",
    ] {
        assert_eq!(
            runs.iter().filter(|run| run.0 == value).count(),
            1,
            "{value}"
        );
    }
    let x = |value: &str| runs.iter().find(|run| run.0 == value).unwrap().1;
    assert_eq!(x("$100"), x("$150"));
    assert_eq!(x("$20"), x("$30"));
    assert!(x("East") < x("$150"));
    let svg_options = SvgOptions::default();
    let svg = render_svg_with_diagnostics(&source, &svg_options);
    assert_eq!(svg, render_svg_with_diagnostics(&expected, &svg_options));
    assert!(String::from_utf8_lossy(&svg.0).contains("href=\"https://example.com/profit\""));
}
