# HTML table spans in native output

Horizontal `colspan` cells retain merged-cell geometry in the shared AST.
PDF, SVG, and Flow measure and wrap each origin across the combined width of its
columns, recovering the interior gutters. Inline content, links, images, code,
and source ownership belong to that one cell.

PDF emits one logical `/TH` or `/TD` per origin, with `/ColSpan` for merged
cells. Body cells reference the real header origins intersecting their column
range. Repeated headers and continued rows reuse their logical owners. SVG
omits interior borders inside merged cells. Flow supplies one painted and
accessible cell with the combined bounds.

Ordinary HTML export keeps its sanitized spanning markup. String and streaming
HTML generated from lowered or caller-built tables also emit actual `colspan`
cells, including `scope="colgroup"` on merged header cells.
[EPUB export](EPUB_HTML_TABLES.md) preserves supported tables as balanced safe
XHTML too, including captions, row groups and rich cell content; it does not use
this native projection for those tables.

## Supported scope and fallbacks

Horizontal merging applies when every HTML cell has the default vertical span
of one. Any table using `rowspan`, including `rowspan="0"`, keeps the complete
rectangular projection: each authored cell stays at its original upper-left
grid position, with empty covered slots. Values following a vertical span stay
under the correct columns. Coupled row heights, vertical merging across pages,
and arbitrary multi-level headers remain unsupported.

PDF and SVG horizontal panels retain every complete span they contain. If a
merged header crosses the edge of a panel, its label and links appear over
the columns it covers in each panel. The tagged PDF associates data cells
with that panel’s actual header and records its visible column count. For
example, a five-column heading split after the second column labels two
columns in the first panel and three in the next.

A cut body span keeps its rectangular slots. Its value remains at the source
origin, including when column zero repeats as row context. Other merged
cells in the same panel keep their full width and header associations.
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
  `tfoot`. Horizontal geometry follows that final row order.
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
links, and accessible cell bounds still belong to each authored origin.

Overlapping spans, spans requiring extra implied rows beyond an authored row
group, and over-budget grids retain every authored row as readable paragraphs
with visible cell separators and an emphasized first row. This preserves
content without claiming every browser recovery rule.

Tables without spans keep their previous native layout and sparse-grid policy.
Lowering is idempotent and never mutates the source document.

## Library representation

`Table` has a sparse `col_spans: Vec<TableColumnSpan>` field. Each entry
contains the header/body `row` (header is zero, body rows start at one),
physical origin `column`, and a `span` of at least two columns. Entries must
be sorted by `(row, column)`, nonoverlapping, wholly inside an existing row,
and cover only empty slots after their origin.

`Table::column_spans()` validates the complete set without allocating a grid.
Invalid metadata selects ordinary rectangular behavior for the whole table.
Lowering validates before transforming cell contents, so removing an empty
HTML wrapper cannot reactivate invalid metadata that covered source content.

Existing callers constructing `Table` literals should add
`col_spans: Vec::new()` or use `..Table::default()`.
`Table::column_count()` includes alignment entries and ragged rows.
Cloning, safe HTML lowering, book assembly, and note preparation retain
geometry. Semantic comparison notices span-only changes, and PDF layout caches
distinguish merged and rectangular tables.

## Verification

The focused regression targets cover:

- `tests/table_column_spans_test.rs`: shared geometry, reordered footers,
  omitted closes, invalid metadata, HTML streaming parity, notes, and semantic
  changes.
- `tests/pdf_table_colspan_test.rs`: decoded font widths and text operators,
  combined-cell bounds, actual header IDs, empty origins, multipage ownership,
  panel fallback, and cache separation.
- `src/svg/table_span_tests.rs`: final glyph positions, omitted interior
  rules, rich links, complete spans in multiple panels, repeated context,
  invalid metadata, and fallback limited to affected panels.
- `src/flow_display/table_span_tests.rs`: normalized HTML, real-font layout,
  accessible bounds, source ownership, batching independence, and budgets.
- `tests/safe_html_table_spans_test.rs`: vertical-span projection, row
  groups, malformed input, bounds, source retention, and rectangular PDF/SVG
  behavior.

The attribute and placement rules follow the
[HTML table model](https://html.spec.whatwg.org/multipage/tables.html#forming-a-table)
and [HTML integer parsing](https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-non-negative-integers).
