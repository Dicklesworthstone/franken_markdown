# HTML table spans in native output

HTML tables containing `rowspan` and `colspan` retain their physical column
positions when the shared safe-HTML pass prepares them for PDF, SVG, and other
native-table consumers. A value following a row-spanning label no longer moves
under that label's column on the next row.

The native Markdown table AST represents a rectangular grid, not merged cells.
The projection places each authored cell once, at the upper-left origin of its
HTML span, and leaves the covered slots empty. It preserves inline content,
links, images, code, nested-cell content, and source ownership. It does not paint
merged borders, center content across a span, or introduce multi-level PDF
header associations. Ordinary HTML export keeps the existing sanitized HTML
with its real span attributes, so browsers retain their merged-cell rendering.
[EPUB export](EPUB_HTML_TABLES.md) preserves supported tables as balanced safe
XHTML too, including captions, row groups and rich cell content; it does not use
this native projection for those tables.

## Groups and bounds

The projection follows the HTML table model for supported, non-overlapping
cells:

- Attributes use the existing sanitizer's admission: trim outer whitespace,
  then accept one through six ASCII digits. Rejected attributes behave as
  absent on both safe HTML and native surfaces.
- `colspan` defaults to one, treats zero as one, and is capped at 1,000.
- `rowspan` defaults to one and is capped at 65,534. Zero reaches the end of
  its current row group.
- `thead`, each `tbody`, each `tfoot`, and intervening implicit row groups
  have separate span ownership. Missing cell, row, and group closing tags do
  not carry occupation into a new group.
- Footer groups are placed after the other groups when a spanned table has
  an early `tfoot`, as in the HTML table model.
- Explicit empty rows covered by a span retain their positions. Nested tables
  maintain independent occupation state.

The planner checks the complete rectangular grid before allocating it. It
allows at most 512K synthesized empty slots, using the same allowance as the
existing sparse-table policy. Planning retains one occupation row and one
origin per authored cell; it never expands a span into a dense temporary grid.

Overlapping spans, spans that require additional implied rows beyond the
authored row group, and grids exceeding the allowance retain all authored rows
as paragraphs with visible cell separators and a strong first row. This bounded
fallback avoids silently moving values into different columns. It does not
claim to implement browser recovery for every malformed HTML table.

Tables without spans keep their previous native layout and sparse-grid policy.
The projection is idempotent and never mutates the source document.

## Verification

`tests/safe_html_table_spans_test.rs` covers physical column assignment, row
groups and zero spans, omitted closes, empty covered rows, nested tables,
overlap and resource fallback, attribute bounds, unchanged sanitized HTML,
and equality with independently authored rectangular PDF/SVG documents. Its
PDF reader decodes the emitted font maps and text operators to check that every
source label appears once and the financial values remain in the right columns.

The attribute and placement rules follow the
[HTML table model](https://html.spec.whatwg.org/multipage/tables.html#forming-a-table)
and [HTML integer parsing](https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-non-negative-integers).
