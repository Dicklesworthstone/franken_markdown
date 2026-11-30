//! Actual EPUB preparation, with complete source/native controls.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::ast::{Document, Inline, List, ListItem};
use crate::safe_html::{lower_for_epub, lower_html_block};

fn canonical(source: &str) -> String {
    canonical_table(&pieces(source)).expect("supported table")
}

#[test]
fn spanning_headers_and_row_groups_keep_their_real_cells() {
    let source = "<table><caption>Annual <em>report</em></caption><thead>\
        <tr><th rowspan=2>Region<th colspan=2 scope=colgroup>2026\
        <tr><th scope=col>Sales<th scope=col>Profit</thead><tbody>\
        <tr><th rowspan=0 scope=rowgroup>East<td>100<td>20\
        <tr><td>150<td><a href='https://example.com/profit?a=1&amp;b=2'>30</a></table>";
    let table = canonical(source);
    assert_eq!(
        table,
        "<table><caption>Annual <em>report</em></caption><thead>\
         <tr><th rowspan=\"2\">Region</th><th colspan=\"2\" scope=\"colgroup\">2026</th></tr>\
         <tr><th scope=\"col\">Sales</th><th scope=\"col\">Profit</th></tr></thead><tbody>\
         <tr><th rowspan=\"0\" scope=\"rowgroup\">East</th><td>100</td><td>20</td></tr>\
         <tr><td>150</td><td><a href=\"https://example.com/profit?a=1&amp;b=2\">30</a></td></tr>\
         </tbody></table>"
    );
    assert_eq!(table.matches("<th ").count(), 5);
    assert_eq!(table.matches("<td>").count(), 4);
    assert_eq!(canonical(&table), table);
}

#[test]
fn rich_cells_keep_blocks_nested_tables_and_non_numeric_superscripts() {
    let source = "<table><tr><td><p>One<p>Two<ul><li>A<li>B</ul>\
        <dl><dt>Term<dd>Definition<dt>Next<dd>Last</dl>\
        <pre>A &lt; B\n  code</pre><table><tr><td colspan=2>Nested</table>\
        H<sub>n</sub> x<sup>β</sup><br><wbr><img src='figure.svg' width=20 alt='A &amp; B'>\
        </td></tr></table>";
    let table = canonical(source);
    assert_eq!(table.matches("<table>").count(), 2);
    assert!(table.contains("<p>One</p><p>Two</p><ul><li>A</li><li>B</li></ul>"));
    assert!(table.contains("<dl><dt>Term</dt><dd>Definition</dd><dt>Next</dt><dd>Last</dd></dl>"));
    assert!(table.contains("<pre>A &lt; B\n  code</pre>"));
    assert!(table.contains("<table><tbody><tr><td colspan=\"2\">Nested</td></tr></tbody></table>"));
    assert!(table.contains("H<sub>n</sub> x<sup>β</sup><br><wbr>"));
    assert!(table.contains("<img src=\"figure.svg\" alt=\"A &amp; B\" width=\"20\">"));
}

#[test]
fn accepted_attribute_duplicates_become_single_xml_attributes() {
    let table = canonical(
        "<table title='first' title='second'><tr>\
         <th colspan=bogus colspan=2 colspan=3 scope=bad scope=COLGROUP>Header</th></tr>\
         <tr><td rowspan=-1 rowspan=0 rowspan=2>A</td><td>First</td></tr>\
         <tr><td>Second</td></tr></table>",
    );
    assert!(table.starts_with("<table title=\"first\">"));
    assert!(table.contains("<th colspan=\"2\" scope=\"colgroup\">Header</th>"));
    assert!(table.contains("<td rowspan=\"0\">A</td>"));
    for unwanted in [
        "second",
        "bogus",
        "colspan=\"3\"",
        "rowspan=\"2\"",
        "scope=\"bad\"",
    ] {
        assert!(!table.contains(unwanted), "{unwanted}: {table}");
    }
    assert_eq!(canonical(&table), table);
    assert_eq!(
        canonical("<table><tr><td colspan=999999>Wide</td></tr></table>"),
        "<table><tbody><tr><td colspan=\"1000\">Wide</td></tr></tbody></table>"
    );
    assert_eq!(
        unique_attributes("<td rowspan=\"999999\" rowspan=\"1\">"),
        "<td rowspan=\"65534\">"
    );
}

#[test]
fn early_footer_and_late_header_have_canonical_group_order() {
    let table = canonical(
        "<table><tfoot><tr><td>Footer</tfoot>\
         <tr><td rowspan=0>A<td>One<tr><td>Two\
         <thead><tr><th>Key<th>Value</thead>\
         <tbody><tr><td>B<td>Three</table>",
    );
    assert_eq!(
        table,
        "<table><thead><tr><th>Key</th><th>Value</th></tr></thead>\
         <tbody><tr><td rowspan=\"0\">A</td><td>One</td></tr><tr><td>Two</td></tr></tbody>\
         <tbody><tr><td>B</td><td>Three</td></tr></tbody>\
         <tfoot><tr><td>Footer</td></tr></tfoot></table>"
    );
}

#[test]
fn tables_keep_native_quote_list_and_note_ownership() {
    let raw = "<blockquote><p>Before</p><table><tr><td colspan=2>Value</table>\
        <p>After</p></blockquote><ul><li><p>Item</p><table><tr><td>Nested</table></ul>";
    let lowered = lower(raw);
    let [Block::BlockQuote(quoted), Block::List(list)] = lowered.as_slice() else {
        panic!("containers changed: {lowered:?}");
    };
    assert!(matches!(
        quoted.as_slice(),
        [
            Block::Paragraph(_),
            Block::HtmlBlock(_),
            Block::Paragraph(_)
        ]
    ));
    assert!(matches!(
        list.items[0].blocks.as_slice(),
        [Block::Paragraph(_), Block::HtmlBlock(_)]
    ));

    let doc = Document {
        blocks: vec![Block::BlockQuote(vec![Block::List(List {
            ordered: true,
            start: 4,
            tight: false,
            items: vec![ListItem {
                task: Some(true),
                blocks: vec![Block::FootnoteDefinition {
                    id: "n".into(),
                    blocks: vec![Block::HtmlBlock("<table><tr><td>Note</table>".into())],
                }],
            }],
        })])],
    };
    let original = doc.clone();
    let (epub, _) = lower_for_epub(&doc);
    let Block::BlockQuote(quote) = &epub.blocks[0] else {
        panic!("quote")
    };
    let Block::List(list) = &quote[0] else {
        panic!("list")
    };
    let Block::FootnoteDefinition { blocks, .. } = &list.items[0].blocks[0] else {
        panic!("note")
    };
    assert!(matches!(blocks.as_slice(), [Block::HtmlBlock(table)] if table.contains(">Note</td>")));
    assert_eq!(doc, original);
    assert_ne!(epub.as_ref(), crate::safe_html::lower(&doc).as_ref());
}

#[test]
fn adjacent_raw_and_native_headings_keep_exact_origin_order() {
    let doc = Document {
        blocks: vec![
            Block::HtmlBlock(
                "<h1>Repeat</h1><table><caption><h2>Caption</h2></caption>\
                 <tr><td>Value</table><h2>After</h2>"
                    .into(),
            ),
            Block::Heading {
                level: 2,
                inlines: vec![Inline::Text("Repeat".into())],
            },
        ],
    };
    let (lowered, origins) = lower_for_epub(&doc);
    assert_eq!(origins, Some(vec![None, None, Some(0)]));
    assert!(matches!(
        lowered.blocks.as_slice(),
        [
            Block::Heading { level: 1, .. },
            Block::HtmlBlock(_),
            Block::Heading { level: 2, .. },
            Block::Heading { level: 2, .. }
        ]
    ));
    assert_eq!(lower_for_epub(&lowered).0.as_ref(), lowered.as_ref());
}

#[test]
fn ordinary_html_and_preformatted_table_looking_source_keep_native_behavior() {
    for source in [
        "<p>Plain <strong>strong</strong> text</p><h2>Title</h2>",
        "<pre>&lt;table&gt;\n  code\n&lt;/table&gt;</pre><p>Tail</p>",
        "<pre>Before<table><tr><td>Literal</td></tr></table>After</pre>",
        "<p><code>&lt;table&gt;</code> remains code.</p>",
        "<!-- <table><tr><td>hidden</td></tr></table> --><p>Visible</p>",
    ] {
        assert_eq!(lower(source), lower_html_block(source), "{source}");
    }
    let doc = Document {
        blocks: vec![Block::Paragraph(vec![Inline::Text("Unchanged".into())])],
    };
    assert!(matches!(
        lower_for_epub(&doc).0,
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn unsupported_structural_tags_in_cell_code_keep_the_complete_native_fallback() {
    for source in [
        "<table><tr><td><pre>Before<table><tr><td>Literal</td></tr></table>After</pre>\
         Cell tail</td></tr></table><p>Document tail</p>",
        "<table><tr><td><pre>Before</table>After</pre>Cell tail</td></tr></table>\
         <p>Document tail</p>",
        "<table><tr><td><code>Before<table><tr><td>Literal</td></tr></table>After</code>\
         Cell tail</td></tr></table><p>Document tail</p>",
    ] {
        assert_eq!(lower(source), lower_html_block(source), "{source}");
    }
    let escaped = canonical(
        "<table><tr><td><pre>&lt;table&gt; literal &lt;/table&gt;</pre></td></tr></table>",
    );
    assert!(escaped.contains("<pre>&lt;table&gt; literal &lt;/table&gt;</pre>"));
}

#[test]
fn overlap_cross_group_and_duplicate_sections_keep_complete_native_content() {
    for source in [
        "<table><tr><th>First<th rowspan=2>Held<tr><td colspan=2>Overlap</table>",
        "<table><thead><tr><th rowspan=2>Crossed<th>Head</thead>\
         <tbody><tr><td>Body<td>Tail</table>",
        "<table><caption>First</caption><caption>Second</caption><tr><td>Value</table>",
        "<table>Outside cell<tr><td>Inside cell</table>",
    ] {
        assert!(canonical_table(&pieces(source)).is_none(), "{source}");
        assert_eq!(lower(source), lower_html_block(source), "{source}");
    }
}

#[test]
fn span_and_nesting_limits_refuse_before_expanding_the_source() {
    let mut oversized = "<table><tr><th colspan=1000>Heading</th></tr>".to_string();
    for _ in 0..525 {
        oversized.push_str("<tr><td>Value</td></tr>");
    }
    oversized.push_str("</table>");
    assert!(canonical_table(&pieces(&oversized)).is_none());
    assert_eq!(lower(&oversized), lower_html_block(&oversized));
    let nested = format!(
        "{}Kept{}",
        "<table><tr><td>".repeat(12),
        "</td></tr></table>".repeat(12)
    );
    assert!(canonical_table(&pieces(&nested)).is_none());
    assert_eq!(lower(&nested), lower_html_block(&nested));
}

#[test]
fn unknown_markup_and_surrounding_text_are_retained_without_new_authority() {
    let source = "<p>Before &amp; safe</p><table onclick='bad()' style='position:fixed'>\
        <tr><td><script>alert('x')</script>\
        <a href='javascript:bad()' onclick='bad()'>Text</a>\
        <img src='first.svg' src='other.svg' onerror='bad()' alt='A &amp; B'>\
        </td></tr></table><p>After &lt; safe</p>";
    let blocks = lower(source);
    let [
        Block::Paragraph(before),
        Block::HtmlBlock(table),
        Block::Paragraph(after),
    ] = blocks.as_slice()
    else {
        panic!("surrounding content lost: {blocks:?}");
    };
    assert_eq!(before, &[Inline::Text("Before & safe".into())]);
    assert_eq!(after, &[Inline::Text("After < safe".into())]);
    assert!(table.contains("&lt;script&gt;alert('x')&lt;/script&gt;"));
    assert!(!table.contains("onclick"));
    assert!(!table.contains("onerror"));
    assert!(!table.contains("style="));
    assert!(!table.contains("other.svg"));
    // The real allowlist applies the caller's URL policy to the canonical
    // fragment, so structural preservation cannot grant an active URL.
    let mut output = String::new();
    let mut sanitizer = Sanitizer::default();
    let mut seen = Vec::new();
    sanitizer.feed(table, 0, &mut output, &mut |url, kind, out| {
        seen.push((url.to_owned(), kind));
        if url.starts_with("javascript:") {
            false
        } else {
            push_escaped(url, out);
            true
        }
    });
    sanitizer.close_to(0, &mut output);
    assert!(!output.contains("href=\"javascript:"));
    assert!(output.contains("<a>Text</a>"));
    assert!(output.contains("src=\"first.svg\""));
    assert_eq!(seen.len(), 2);
}

#[test]
fn multiple_islands_and_unclosed_final_tables_keep_every_tail() {
    let source = "<table><tr><td>First</td></tr></table><p>Between</p>\
        <table><tr><td>Second";
    let blocks = lower(source);
    assert!(matches!(
        blocks.as_slice(),
        [Block::HtmlBlock(first), Block::Paragraph(_), Block::HtmlBlock(last)]
        if first.contains(">First</td>") && last.ends_with(">Second</td></tr></tbody></table>")
    ));
}
