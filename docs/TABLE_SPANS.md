# Merged table cells

Safe HTML tables lower to the shared `Table` AST with a physical row/column
grid. The origin of a merged cell owns its inlines; every covered position is
an empty cell. `col_spans` and `row_spans` retain the rectangle's width and
height independently. Matching entries at the same origin describe one cell.

```rust
use franken_markdown::{Inline, Table, TableColumnSpan, TableRowSpan};

let table = Table {
    head: vec![vec![Inline::Text("Region".into())], vec![Inline::Text("Value".into())]],
    rows: vec![
        vec![vec![Inline::Text("Combined result".into())], vec![]],
        vec![vec![], vec![]],
    ],
    col_spans: vec![TableColumnSpan { row: 1, column: 0, span: 2 }],
    row_spans: vec![TableRowSpan { row: 1, column: 0, span: 2 }],
    ..Table::default()
};
let spans = table.spans().expect("valid merged rectangle");
let mut cursor = spans.cursor();
cursor.advance_to(2);
let owner = cursor.cell(1);
assert_eq!((owner.row, owner.column), (1, 0));
assert_eq!((owner.row_span, owner.column_span), (2, 2));
```

## Admission and ownership

`Table::spans()` validates both sparse lists together. Origins must be sorted
and unique within each list. Extents must fit existing source rows and cells,
rectangles must not overlap, and all covered positions must be empty. Invalid
metadata selects the ordinary rectangular table as a whole; it cannot conceal
source text. `column_spans()` and `row_spans()` use this same admission.

The cursor returns a logical owner for every queried physical slot. A slot
is an origin when its coordinates match the returned owner's coordinates.
Forward row traversal retains only active sparse intervals; it does not
allocate a second dense grid. Moving backwards restarts the sweep.

Safe HTML lowering resolves `rowspan="0"` to the end of its explicit or
implicit row group. Footer groups move to their final positions before span
coordinates are recorded. Existing overlap, cross-group, implied-row, and
padding-budget checks remain in force. Unsupported HTML tables keep the
existing complete textual fallback.

Geometry is admitted before inline HTML is lowered. Removing an empty HTML
wrapper cannot reactivate metadata that originally covered nonempty source.
Semantic document comparison includes both dimensions of admitted geometry.

## HTML and EPUB

String and streaming HTML emit each origin once with its `colspan` and
`rowspan`; covered cells do not create extra tags. EPUB serialization preserves
these attributes for caller-built or already lowered native tables. Original
safe HTML table islands also retain their authored row-group structure.

The shared AST retains its existing single-header-row contract. If a merged
cell starts in row zero and continues below it, native HTML places all rows in
one `tbody` while retaining `th` for the first row. This prevents an invalid
span across a `thead`/`tbody` boundary. It does not reconstruct additional
source header tiers or original `scope` attributes.

The AST accepts extents bounded by the actual supplied grid, including very
large caller-built tables. HTML browsers cap positive `colspan` at 1,000 and
positive `rowspan` at 65,534. Native HTML serialization writes the resolved
extent; values above browser limits therefore cannot preserve the complete
native geometry in a browser. For an authored HTML cell spanning a row group
larger than 65,534 rows, retain the original safe HTML island with `rowspan="0"`
instead of round-tripping it through the flattened native table. Native
geometry is not silently clamped to browser attribute limits.

## Column panels

Projection into narrow output panels preserves complete rectangles. A cut
header labels each visible column group. A body cell's content stays only in
panels selecting its source origin, including deliberately repeated
column-zero context; its reduced horizontal shape is
reported by the renderer's existing table-span fallback warning. A cut body
rectangle retains its vertical extent at that visible origin, and standalone
vertical spans retain their full height. A panel selecting only covered
columns does not receive a copy of the body cell's content.

## PDF layout and structure

PDF wraps each merged origin at its final combined column measure, then shares
its required line capacity across the source rows it owns. Ordinary cells
establish each row's minimum depth; spanning cells add the remaining demand.
This layout is solved before page breaks. The content can continue alongside
later source-row cells and onto later pages while retaining the same origin.

The logical `/TH` or `/TD` records `/RowSpan` and/or `/ColSpan` for its merged
dimensions. Covered slots do not create another cell. Entirely covered rows
retain empty `/TR` elements, preserving the row count represented by
`/RowSpan`. Header IDs, links, formulas and images stay attached to their
original source cell even when their paint moves to another physical row or
page. The PDF layout cache distinguishes both span dimensions.

Retained owner metadata uses sparse intervals for active merged cells rather
than one owner record for every covered grid position. Physical width maps,
wrapped text, and measured inline objects still have their normal layout
storage. Formula ascent and descent are fitted together within rows connected
by a vertical span before wrapping, retaining the applicable repeated-header
reservation. Final ink extents and padding are measured after redistribution.

A native header cell spanning into body rows suppresses independent PDF header
repetition and the separator through that continuing cell. Other eligible
headers retain their established repeated-paint behavior. This does not add
multiple native header tiers or authored row-header scopes; original safe HTML
and EPUB table islands retain their richer header markup.

PDF's `table_span_fallback` still reports a horizontal panel cutting a merged
rectangle. The panel preserves complete rectangles and the vertical extent
of each visible body origin as described above. Invalid public AST metadata
selects the ordinary rectangular representation atomically, preserving every
nonempty source cell. See [PDF accessibility](PDF_ACCESSIBILITY.md) for the
structure contract and regression targets; no test execution or conformance
certification is implied by this API description.
