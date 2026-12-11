# HTML table spans in native output

`colspan` and `rowspan` retain both dimensions of merged-cell geometry in the
shared AST. PDF, SVG, and Flow measure and wrap each origin across the combined
width of its columns, recovering interior gutters, and distribute its required
height across the rows it owns. Inline content, links, images, code, and source
ownership belong to that one cell.

PDF emits one logical `/TH` or `/TD` per origin, with `/ColSpan` and `/RowSpan`
for the dimensions that exceed one. Body cells reference the real header
origins intersecting their column range. Continued text and links retain the
same source cell across row and page boundaries. Entirely covered physical
rows keep empty `/TR` entries so `/RowSpan` counts the actual source rows. SVG
omits interior borders inside merged rectangles. Flow supplies one painted
and accessible cell with the combined bounds and explicit row/column spans.

Ordinary HTML export keeps its sanitized spanning markup. String and streaming
HTML generated from lowered or caller-built tables also emit actual `colspan`
and `rowspan` cells, including `scope="colgroup"` on horizontally merged
header cells. Covered slots do not create extra cell tags.
[EPUB export](EPUB_HTML_TABLES.md) preserves supported tables as balanced safe
XHTML too, including captions, row groups and rich cell content; it does not use
this native projection for those tables.

## Supported scope and fallbacks

Each authored cell retains its original upper-left grid position and complete
validated rectangle, with empty covered slots in the physical AST. Values
following a vertical span stay under the correct columns. Ordinary cells
establish their row's minimum height; spanning cells add only the unmet demand
across their complete extent. PDF solves this shared layout before pagination
and retains the original cell when its text continues onto another page.

The native AST still has one column-header row. It does not reconstruct
arbitrary header tiers or authored row-header scopes. Where a header cell
continues into body rows, PDF suppresses independent header repetition and the
intervening header separator. Other eligible headers retain their existing
repetition policy. Native HTML keeps a header-crossing rectangle in one `tbody`
with `th` cells in its first row, avoiding an invalid span between `thead` and
`tbody`. Original safe HTML and preserved EPUB table islands retain their
authored row groups and header scopes.

PDF and SVG horizontal panels retain every complete span they contain. If a
merged header crosses the edge of a panel, its label and links appear over
the columns it covers in each panel. The tagged PDF associates data cells
with that panel’s actual header and records its visible column count. For
example, a five-column heading split after the second column labels two
columns in the first panel and three in the next.

A cut body span keeps its horizontal rectangular slots while retaining its
vertical extent at the source origin in panels that select that origin. The
value is not copied into a panel selecting only covered columns; column zero
can still repeat deliberately as row context. Other merged cells in the same
panel keep their full rectangle and header associations.
A cut span produces the existing `table_span_fallback` (PDF) or
`svg_table_span_fallback` (SVG) diagnostic. A wider measure can keep the
source span together.

Ordinary pipe tables retain their existing output. Financial pipe-table marker
rows remain unchanged. Caller-built tables combining merged cells with
`Align::Decimal` use ordinary right alignment and keep every authored row;
marker spellings are not interpreted as financial decorations.

## Groups and bounds

The planner follows the existing HTML placement rules for supported,
non-overlapping cells:

- Attributes use the sanitizer's admission: trim outer whitespace, then accept
  one through six ASCII digits. Rejected attributes behave as absent on both
  safe HTML and native surfaces.
- `colspan` defaults to one, treats zero as one, and is capped at 1,000.
- `rowspan` defaults to one and is capped at 65,534. Zero reaches the end of
  its current row group.
- `thead`, each `tbody`, each `tfoot`, and intervening implicit row groups
  have separate span ownership. Omitted closing tags do not carry occupation
  into a new group.
- Footer groups follow the other groups when a spanned table has an early
  `tfoot`. Both geometry dimensions follow that final row order.
- Explicit empty rows covered by a vertical span retain their positions.
  Nested tables maintain independent occupation state.

The complete grid is checked before allocation, with the existing ceiling of
512K synthesized empty slots. Planning keeps one occupation row and one origin
per authored cell, without expanding a dense temporary grid. Flow additionally
admits row geometry against the caller's output-byte budget before allocating
or publishing it. Flow coalesces physical columns when every row hides their
shared boundary inside a merged cell. These groups receive one width allocation
and one pair of outer gutters, so a large authored span does not impose hundreds
of invisible column minima. Any real cell boundary, including one in a later
body row that has not yet been emitted, keeps its own layout constraint. The
original physical grid and its resource limits remain intact; source ownership,
links, and accessible cell bounds still belong to each authored origin. The
shared cursor and PDF's retained owner metadata use active merged intervals
instead of one owner record for every covered grid slot. Wrapped content and
physical column-width maps still participate in renderer resource accounting.

Overlapping spans, spans requiring extra implied rows beyond an authored row
group, and over-budget grids retain every authored row as readable paragraphs
with visible cell separators and an emphasized first row. This preserves
content without claiming every browser recovery rule.

Tables without spans keep their previous native layout and sparse-grid policy.
Lowering is idempotent and never mutates the source document.

## Library representation

`Table` has sparse `col_spans: Vec<TableColumnSpan>` and
`row_spans: Vec<TableRowSpan>` fields. Each entry contains the header/body
`row` (header is zero, body rows start at one), physical origin `column`, and
a `span` of at least two positions in that dimension. Matching entries at
one origin describe one rectangle. Each list must be sorted and unique by
`(row, column)`; rectangles must not overlap, must fit existing rows and cells,
and must cover only empty slots except at their origin.

`Table::spans()` validates both lists together without allocating another
dense grid. `column_spans()` and `row_spans()` use this same atomic admission.
Invalid metadata selects ordinary rectangular behavior for the whole table.
Lowering validates before transforming cell contents, so removing an empty
HTML wrapper cannot reactivate invalid metadata that covered source content.

Existing callers constructing `Table` literals should add
`col_spans: Vec::new()` and `row_spans: Vec::new()`, or use `..Table::default()`.
`Table::column_count()` includes alignment entries and ragged rows.
Cloning, safe HTML lowering, book assembly, and note preparation retain
geometry. Semantic comparison notices span-only changes, and PDF layout caches
distinguish both dimensions of merged and rectangular tables. See the
[shared geometry API and browser attribute limits](TABLE_SPANS.md) for an
example, owner-cursor behavior, and the limits of round-tripping very large
native extents through HTML.

## Verification

The focused regression targets cover:

- `tests/table_column_spans_test.rs`: shared geometry, reordered footers,
  omitted closes, invalid metadata, HTML streaming parity, notes, and semantic
  changes.
- `tests/table_row_spans_test.rs`: paired dimensions, sparse owner traversal,
  invalid and overlapping metadata, header-crossing HTML groups, streaming
  parity, lowering admission, and semantic changes.
- `tests/pdf_table_colspan_test.rs`: decoded font widths and text operators,
  combined-cell bounds, actual header IDs, empty origins, multipage ownership,
  panel fallback, and cache separation.
- `tests/pdf_table_rowspan_test.rs`: decoded glyphs and marked-content owners,
  shared row heights, multipage cells, repeated-header admission, empty covered
  rows, rich-object bounds, mixed formula ink, panels, and cache separation.
- `src/svg/table_span_tests.rs`: final glyph positions, omitted interior
  rules, rich links, complete spans in multiple panels, repeated context,
  invalid metadata, and fallback limited to affected panels.
- `src/flow_display/table_span_tests.rs`: normalized HTML, real-font layout,
  accessible bounds, source ownership, batching independence, and budgets.
- `tests/safe_html_table_spans_test.rs`: two-dimensional projection, row groups,
  malformed input, bounds, source retention, and shared PDF/SVG geometry.

These entries identify regression coverage in source. They do not record an
executed test result for a particular revision or establish external PDF/UA
certification.

The attribute and placement rules follow the
[HTML table model](https://html.spec.whatwg.org/multipage/tables.html#forming-a-table)
and [HTML integer parsing](https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-non-negative-integers).
