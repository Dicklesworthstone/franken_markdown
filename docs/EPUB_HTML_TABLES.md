# HTML tables in EPUB publications

Single-document and book EPUB exports preserve supported HTML tables as
balanced XHTML. Spanning cells remain real spanning cells; they are not
replaced by the native rectangular projection used for PDF, SVG and Flow.

This keeps captions, multiple header rows, row and column headers, explicit
row groups, nested tables, and rich content inside cells. A financial value
under a two-column year heading therefore keeps that association in a
reflowable reader.

## Authoring

For example:

~~~html
<table>
  <caption>Annual results</caption>
  <thead>
    <tr><th rowspan="2" scope="col">Region</th>
        <th colspan="2" scope="colgroup">2026</th></tr>
    <tr><th scope="col">Sales</th><th scope="col">Profit</th></tr>
  </thead>
  <tbody>
    <tr><th rowspan="0" scope="rowgroup">East</th>
        <td>$100</td><td>$20</td></tr>
    <tr><td>$150</td><td><a href="details.md#profit">$30</a></td></tr>
  </tbody>
</table>
~~~

Cell content can include the existing safe HTML subset: paragraphs, lists,
definition lists, quotations, preformatted text, inline formatting, links and
images. Non-numeric superscripts and subscripts retain their markup. A nested
table belongs to a cell and has independent row groups and span ownership.

Tables remain inside their source quotation, list item or footnote. Heading
and note navigation outside the table uses the same EPUB preparation in both
publication and link preflight. Headings within a table remain cell/caption
content rather than acquiring generated document-outline entries.

## Normalization and limits

The preparation makes common HTML shorthand explicit before producing XML:

- Missing cell, row and row-group endings are closed at their owning boundary.
  Direct table rows receive an explicit body group.
- Captions, column-header groups, body groups and footer groups are emitted in
  that order. An early footer remains the footer.
- Optional paragraph, list-item and definition-item endings inside cells become
  sibling blocks.
- Duplicate attributes retain the first value accepted by the existing
  allowlist. Attribute values and text use XML-safe escaping; named HTML
  entities become their Unicode characters.
- Column spans are clamped to 1–1,000. Row spans are clamped to 0–65,534; zero
  reaches the end of that row group.
- Header scope accepts only row, col, rowgroup and colgroup.
- Void elements have XML closing syntax in the final XHTML.

This is a bounded supported-table conversion, not a general browser recovery
engine. It uses the existing 32-level HTML nesting limit and span occupation
planner, including the 512K allowance for covered or absent grid slots. It does
not allocate the projected grid on the preserved-table path.

Overlapping spans, spans crossing a row group or requiring unauthored rows,
duplicate caption/header/footer groups, unsupported structural content, and
over-budget tables retain the complete existing native representation. This
may be a rectangular table or readable paragraphs. Structural table tags
inside code or preformatted elements use that complete fallback; escape literal
examples as &lt;table&gt; to keep them as code inside a preserved table.

Ordinary Markdown tables and documents without HTML tables retain their
existing preparation. PDF, SVG and Flow retain their current
[rectangular projection](HTML_TABLE_SPANS.md).

## Links, images and safe output

This does not enable raw HTML passthrough, including when a caller sets the
HTML passthrough option. The ordinary allowlist still escapes unsupported
elements and drops event handlers, styles and other unsupported attributes.

All links still pass the existing URL policy. Book-relative destinations are
rewritten to the selected chapter and heading. Table images use the same
explicit asset bindings, embedded-data admission, deduplication and EPUB
resource manifest as ordinary images. Missing images retain accessible visible
placeholders. The render core does not read files or fetch network resources.

The existing final XML character check still rejects forbidden control
characters rather than returning an invalid archive.

## Verification

The exact preparation cases in src/safe_html/epub_tables/tests.rs cover spans,
row groups, omitted ends, rich and nested cells, duplicate attributes, code
boundaries, unsafe markup, source ownership and bounded complete fallback.

The publication cases in tests/epub/table_spans.rs exercise decoded
single-document and book archive members: real table markup, XML balancing,
heading rewrites, chapter links, explicitly supplied cell images, missing
assets, note semantics, source immutability and deterministic output.

These focused checks do not establish appearance or assistive behavior in
every EPUB reading system.

The conversion follows the
[HTML table model](https://html.spec.whatwg.org/multipage/tables.html)
and the [EPUB XHTML requirements](https://www.w3.org/TR/epub-33/#sec-xhtml).
