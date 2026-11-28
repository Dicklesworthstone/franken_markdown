# Safe HTML in measured Flow

Measured Flow uses the same safe HTML lowering as PDF and SVG. Common README
markup now becomes normal Flow content: lists, quotes, headings, details summaries,
tables, inline emphasis/code/links, line breaks and image occurrences. HTML table
row and column spans use the shared bounded rectangular projection described in
[HTML_TABLE_SPANS.md](HTML_TABLE_SPANS.md).

The parser still runs once. The source document stays immutable, and every
introduced Flow block retains its original enclosing parser block span. Several
rendered children can share that span. Copy Source returns the original markup;
it does not pretend to select exact HTML tags or individual inline syntax.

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

Unsupported or unsafe HTML remains visible inert text under the existing shared
lowering rules. This feature adds no HTML execution, URL activation policy,
network access, merged-cell painting or precise nested source spans.
