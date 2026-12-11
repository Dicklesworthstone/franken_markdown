# Safe HTML in measured Flow

Measured Flow uses the same safe HTML lowering as PDF and SVG. Common README
markup now becomes normal Flow content: lists, quotes, headings, details summaries,
tables, inline emphasis/code/links, line breaks and image occurrences. HTML table
row and column spans use the shared validated cell geometry described in
[HTML_TABLE_SPANS.md](HTML_TABLE_SPANS.md).

The parser still runs once. The source document stays immutable, and every
introduced Flow block retains its original enclosing parser block span. Several
rendered children can share that span. Copy Source returns the original markup;
it does not pretend to select exact HTML tags or individual inline syntax.

## Merged table cells

Each admitted merged cell owns its full row-and-column rectangle. Covered
source slots remain empty in the semantic grid and emit no extra glyphs,
interior borders or reading cells. The shaped preview measures each owner at
the final shared column width, establishes ordinary row heights, and expands
participating rows when a vertical owner's text, math or image needs more space.
Its reading cell and painted border use the combined height.

Height planning includes prepared continuation rows before the first output
batch. A header spanning later rows therefore has the same geometry in a partial
and completed emission with the same resources. New image dimensions or layout
options still require a fresh layout. The estimate-only API preserves the same
ownership and vertical extent using its established text estimates.

Browser reading cells carry optional positive `rowSpan` and `columnSpan` counts.
Covered positions do not create empty DOM cells or duplicate search text, and
inline links retain the physical source column of their owner. The DOM reader
uses native table attributes; browsers cap a positive `rowspan` at 65,534, so an
extremely large `rowspan=0` group can exceed the DOM representation even though
the measured display retains its complete admitted extent.

## Navigation and notes

Markdown headings keep their original Flow IDs and compatibility aliases even
when HTML introduces an earlier heading or changes the visible form of subscript
and superscript digits. Introduced HTML headings receive collision-free IDs
after the original names and aliases have been reserved. This is a Flow
navigation policy; HTML/PDF/EPUB publication retains its existing heading policy.
Arbitrary HTML `id` attributes are not admitted as navigation authority.

Footnotes are resolved from the lowered semantic document. Their rich HTML
bodies use the normal Flow blocks, numbered note targets and original definition
spans. Extended-profile page-break comments become rules before comment removal;
CommonMark-profile comments remain invisible.

## Images and publication

Supported HTML images use normal host-authorized Flow asset requests. The core
does not fetch URLs. If native code/pre lowering erases an image occurrence that
HTML publication can retain, Flow keeps an invisible publication-only ownership
record. It has no painted content, reading text or spacing, and it retains its
source span and ordinary generation fencing. Repeated occurrences remain
distinct; lowering does not issue a second grant for an image it already paints.

## Resource limits

Flow audits the original AST before lowering and the normalized AST before
projection. Existing source, nesting, output, image count, image byte and geometry
limits remain active; a failed preparation publishes no partial output and its
error is sticky.

The shared lowerer also accepts a Flow-only cumulative synthetic-cell budget,
derived from the host's AST node limit. It charges every empty table grid cell
before allocating dense padding across all HTML groups. A tighter host limit
refuses the preparation. It does not silently choose a different table layout.
The existing per-table 512K padding ceiling and source-row text fallback remain
unchanged for native export and Flow.

Both cell-span maps count toward retained output bytes before allocation.
Additional height measurement charges the existing cumulative shaping, line,
link and math limits; it retains only row heights and one cell's scratch display
at a time. A failed shaped layout returns no partial display list.

Unsupported or unsafe HTML remains visible inert text under the existing shared
lowering rules. This feature adds no HTML execution, URL activation policy,
network access or precise nested source spans.
