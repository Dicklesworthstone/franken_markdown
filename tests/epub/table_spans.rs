//! Real tables in single-document and book EPUBs, through decoded archives.
use super::*;
use franken_markdown::book::BookRenderer;
use franken_markdown::{Block, BookInput, PdfImageAsset, render_html_document, safe_html};

const RESULTS: &str = "<table><caption>Annual <em>results</em></caption><thead>\
    <tr><th rowspan=2 scope=col>Region<th colspan=2 scope=colgroup>2026\
    <tr><th scope=col>Sales<th scope=col>Profit</thead><tbody>\
    <tr><th rowspan=0 scope=rowgroup>East<td>$100<td>$20\
    <tr><td>$150<td><a href='https://example.com/profit'>$30</a></table>\n";

fn assert_table(body: &str) {
    assert_well_formed_xml(body);
    assert!(
        body.contains("<caption>Annual <em>results</em></caption>"),
        "{body}"
    );
    assert!(
        body.contains("<th rowspan=\"2\" scope=\"col\">Region</th>"),
        "{body}"
    );
    assert!(
        body.contains("<th colspan=\"2\" scope=\"colgroup\">2026</th>"),
        "{body}"
    );
    assert!(
        body.contains("<th rowspan=\"0\" scope=\"rowgroup\">East</th>"),
        "{body}"
    );
    assert!(
        body.contains(
            "<tr><td>$150</td><td><a href=\"https://example.com/profit\">$30</a></td></tr>"
        ),
        "{body}"
    );
    assert_eq!(
        body.matches("<td>").count(),
        4,
        "covered slots must not become invented cells"
    );
    for value in [
        "Region", "2026", "Sales", "Profit", "East", "$100", "$20", "$150", "$30",
    ] {
        assert_eq!(body.matches(value).count(), 1, "source cell {value}");
    }
}

#[test]
fn single_document_and_book_epubs_preserve_spanning_table_structure() {
    let doc = parse_markdown(RESULTS);
    let original = doc.clone();
    let options = HtmlOptions::default();
    let single = epub::render_epub(&doc, &options).unwrap();
    assert_table(&entry_text(&single, "OEBPS/chapter-1.xhtml"));
    assert_eq!(doc, original);
    assert_eq!(single, epub::render_epub(&doc, &options).unwrap());
    let renderer = BookRenderer::new(&[BookInput {
        path: "reports/results.md".into(),
        source: RESULTS.into(),
    }])
    .unwrap();
    let book = renderer.render_epub().unwrap();
    assert_table(&entry_text(&book, "OEBPS/chapter-1.xhtml"));
    assert_eq!(book, renderer.render_epub().unwrap());

    // Native consumers retain physical source slots and both span dimensions.
    let native = safe_html::lower(&doc);
    let Block::Table(table) = &native.blocks[1] else {
        panic!("caption plus native table expected: {native:?}");
    };
    assert_eq!(table.head.len(), 3);
    assert_eq!(table.rows.len(), 3);
    assert!(table.head[2].is_empty());
    assert!(table.rows[2][0].is_empty());
    assert_eq!(table.column_spans().unwrap().len(), 1);
    assert_eq!(table.row_spans().unwrap().len(), 2);
    let html = render_html_document(&doc, &options).unwrap();
    assert!(html.contains("rowspan=\"2\""));
    assert!(html.contains("colspan=\"2\""));
}

#[test]
fn caller_supplied_native_rectangles_survive_epub_serialization() {
    let source = parse_markdown(RESULTS);
    let native = safe_html::lower(&source);
    let archive = epub::render_epub(&native, &HtmlOptions::default()).unwrap();
    let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&body);
    assert_eq!(body.matches("rowspan=\"2\"").count(), 2);
    assert_eq!(body.matches("colspan=\"2\"").count(), 1);
    assert!(body.contains("<th rowspan=\"2\">Region</th>"), "{body}");
    assert!(body.contains("<td rowspan=\"2\">East</td>"), "{body}");
    assert!(
        body.contains(
            "<tr><td>$150</td><td><a href=\"https://example.com/profit\">$30</a></td></tr>"
        ),
        "{body}"
    );
    assert!(!body.contains("<td></td>"));
    assert!(!body.contains("<thead>"));
    assert_eq!(
        archive,
        epub::render_epub(&native, &HtmlOptions::default()).unwrap()
    );
}

#[test]
fn table_islands_share_exact_heading_rewrites_with_epub_navigation() {
    let source = "[Heading](#repeat)\n\n\
        <h1>Repeat</h1><table><caption><h2>Repeat</h2></caption><tr>\
        <td><a href='#repeat'>Cell target</a></td></tr></table><h2>After</h2>\n\n\
        # Repeat\n\nBody.\n";
    let doc = parse_markdown(source);
    let single = epub::render_epub(&doc, &HtmlOptions::default()).unwrap();
    let renderer = BookRenderer::new(&[BookInput {
        path: "chapter.md".into(),
        source: source.into(),
    }])
    .unwrap();
    for archive in [single, renderer.render_epub().unwrap()] {
        let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        let nav = entry_text(&archive, "OEBPS/nav.xhtml");
        assert_well_formed_xml(&body);
        assert_well_formed_xml(&nav);
        assert!(body.contains("<h1 id=\"repeat\">Repeat</h1>"), "{body}");
        assert!(body.contains("<h1 id=\"repeat-2\">Repeat</h1>"), "{body}");
        assert!(
            body.contains("<caption><h2>Repeat</h2></caption>"),
            "{body}"
        );
        assert!(body.contains("<a href=\"#repeat-2\">Heading</a>"), "{body}");
        assert!(
            body.contains("<a href=\"#repeat-2\">Cell target</a>"),
            "{body}"
        );
        assert!(nav.contains("chapter-1.xhtml#repeat-2"), "{nav}");
        assert!(nav.contains("chapter-1.xhtml#after"), "{nav}");
        assert!(!nav.contains("chapter-1.xhtml#repeat-3"), "{nav}");
    }
}

#[test]
fn rich_cell_assets_and_links_use_the_same_book_resource_authority() {
    let image = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"12\" height=\"6\"><rect width=\"12\" height=\"6\"/></svg>";
    let source = "# Start\n\n<table><tr><th>Illustration<th>Target<tr><td>\
        <a href='../target.md#part-0--details'><img src='../assets/chart.svg' alt='Chart &amp; detail' width=42 onerror='bad()'></a>\
        <td><p>Read <em>carefully</em>.</p><ul><li>First<li>Second</ul>\
        <table><tr><td colspan=2>Nested</table>H<sub>n</sub> x<sup>β</sup>\
        </td></tr><tr><td colspan=2><img src='missing.svg' alt='Missing illustration'></td></tr></table>\n";
    let mut renderer = BookRenderer::new(&[
        BookInput {
            path: "guide/start.md".into(),
            source: source.into(),
        },
        BookInput {
            path: "target.md".into(),
            source: "# PART 0 — Details\n\nActual target.\n".into(),
        },
    ])
    .unwrap();
    renderer
        .set_image("assets/chart.svg", image.to_vec())
        .unwrap();
    let archive = renderer.render_epub().unwrap();
    let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&body);
    assert!(
        body.contains("href=\"chapter-2.xhtml#part-0-details\""),
        "{body}"
    );
    assert!(body.contains("<img src=\"assets/"), "{body}");
    assert!(body.contains("width=\"42\""), "{body}");
    assert!(
        body.contains("<ul><li>First</li><li>Second</li></ul>"),
        "{body}"
    );
    assert!(
        body.contains("<table><tbody><tr><td colspan=\"2\">Nested</td></tr></tbody></table>"),
        "{body}"
    );
    assert!(body.contains("H<sub>n</sub> x<sup>β</sup>"), "{body}");
    assert!(
        body.contains("[Image unavailable: Missing illustration]"),
        "{body}"
    );
    assert!(!body.contains("src=\"missing.svg\""));
    assert!(!body.contains("onerror"));
    let resources: Vec<_> = parse_central_directory(&archive)
        .into_iter()
        .filter(|entry| entry.name.starts_with("OEBPS/assets/"))
        .collect();
    assert_eq!(
        resources.len(),
        1,
        "only the explicitly supplied image is packaged"
    );
    assert_eq!(entry_text(&archive, &resources[0].name).as_bytes(), image);
    assert_eq!(archive, renderer.render_epub().unwrap());
}

#[test]
fn omitted_end_tags_entities_duplicate_attributes_and_voids_make_valid_xhtml() {
    let source = "<table title='A &amp; B' title='duplicate'><tfoot><tr><td>Footer</tfoot>\
        <thead><tr><th colspan=bad colspan=2 colspan=3>Header</thead>\
        <tbody><tr><td rowspan=0>Row<td>A&nbsp;B &copy; &unknown; <br><hr><wbr>\
        <img src='asset' alt='A &gt; B &quot;quoted&quot;'>\
        <tr><td>Last</table>";
    let image = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";
    let archive = epub::render_epub(
        &parse_markdown(source),
        &HtmlOptions {
            image_assets: vec![PdfImageAsset::new("asset", image.to_vec())],
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&body);
    assert!(body.contains("<table title=\"A &amp; B\">"), "{body}");
    assert!(body.contains("<th colspan=\"2\">Header</th>"), "{body}");
    assert!(!body.contains("duplicate"));
    assert!(!body.contains("colspan=\"3\""));
    assert!(body.contains("A\u{a0}B © &amp;unknown;"), "{body}");
    for tag in ["<br/>", "<hr/>", "<wbr/>"] {
        assert!(body.contains(tag), "{tag}: {body}");
    }
    assert!(
        body.contains("alt=\"A &gt; B &quot;quoted&quot;\""),
        "{body}"
    );
    assert!(body.find("<thead>").unwrap() < body.find("<tbody>").unwrap());
    assert!(body.find("</tbody>").unwrap() < body.find("<tfoot>").unwrap());
}

#[test]
fn tables_inside_quotes_lists_and_notes_retain_publication_structure() {
    let source = "> <table><tr><td colspan=2>Quote table</table>\n\n\
        - <table><tr><td colspan=2>List table</table>\n\n\
        Citation[^n].\n\n[^n]: <table><tr><th>Note header</th></tr>\
        <tr><td colspan=2>Note table</td></tr></table>\n";
    let archive = epub::render_epub(&parse_markdown(source), &HtmlOptions::default()).unwrap();
    let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&body);
    assert!(body.contains("<blockquote>\n<table>"), "{body}");
    assert!(
        body.contains("<li>\n<table>") || body.contains("<li><table>"),
        "{body}"
    );
    assert_eq!(body.matches("colspan=\"2\"").count(), 3, "{body}");
    for text in ["Quote table", "List table", "Note table"] {
        assert_eq!(body.matches(text).count(), 1, "{body}");
    }
    assert!(body.contains("epub:type=\"endnotes\""), "{body}");
    assert!(body.contains("epub:type=\"noteref\""), "{body}");
    assert!(body.contains("epub:type=\"backlink\""), "{body}");
}

#[test]
fn unsupported_tables_and_unsafe_content_keep_readable_complete_output() {
    let source = "<p>Before</p><table><thead><tr><th rowspan=2>Crossed<th>Header</thead>\
        <tbody><tr><td>Body<td>Tail</table><p>After</p>\n\n\
        <table onclick='bad()'><tr><td><script>bad()</script>\
        <a href='javascript:bad()' href='https://example.com/other'>Inert</a>\
        <img src='missing.svg' onerror='bad()' alt='Description'></table>\n";
    let archive = epub::render_epub(
        &parse_markdown(source),
        &HtmlOptions {
            allow_raw_html: true,
            ..HtmlOptions::default()
        },
    )
    .unwrap();
    let body = entry_text(&archive, "OEBPS/chapter-1.xhtml");
    assert_well_formed_xml(&body);
    for text in [
        "Before",
        "Crossed",
        "Header",
        "Body",
        "Tail",
        "After",
        "Inert",
        "Description",
    ] {
        assert!(body.contains(text), "{text}: {body}");
    }
    assert!(
        !body.contains("rowspan=\"2\""),
        "cross-group span keeps the native text fallback"
    );
    assert!(
        body.contains("&lt;script&gt;bad()&lt;/script&gt;"),
        "{body}"
    );
    assert!(!body.contains("<script"));
    assert!(!body.contains("onclick"));
    assert!(!body.contains("onerror"));
    assert!(!body.contains("href=\"javascript:"));
    assert!(!body.contains("href=\"https://example.com/other"));
    assert!(body.contains("[Image unavailable: Description]"), "{body}");
}
