# PDF footnotes

GFM footnotes (`claim[^id]` with `[^id]: note text`) print the way a book
prints them: a superscript mark in the text, and the note at the foot of the
same page, under a short rule, at 85% of the body type sizes. Each mark is a
link to its note.

## Rules

- Notes are numbered by first reference in the body; note-to-note references
  are followed in that order (same numbering as HTML and SVG).
- A note sits on the page that carries its **first** body reference. The page
  builder chooses the body break against a page shortened by the notes its
  lines reference, re-measuring until the chosen lines' notes fit, so a body
  line and its note are never split across pages. Reservations retain the
  actual remaining body height, even below 40 points: if only the citing line
  fits, later body text moves to the next page instead of overlapping notes.
- A note prints in a trailing **Notes** section instead when it cannot sit at
  a page foot:
  - no body line references it (an unreferenced definition, or one referenced
    only from another note), or
  - it is taller than 40% of the page body, where a page holding it would
    carry almost no text, or
  - the first reference shares a line with other notes and their combined
    height, separator, and citing line cannot fit on one page. Eligible notes
    are admitted in note order; the remaining notes use the Notes section.
- Note bodies keep their full block structure: paragraphs, lists, code,
  tables, quotes, mathematics and images.
- When a note starts with an image-only paragraph, its superscript label
  appears in a separate paragraph before the figure. Linked and styled
  images and image galleries keep their figure layout and dimensions; adding
  the note label does not shrink them into inline icons. Images mixed with
  prose retain ordinary inline sizing. A figure that makes its note too tall
  for the page foot keeps its full figure layout in the trailing Notes section.
- Note marks link to the note (a `/Link` annotation with a `/Dest`), including
  notes moved to the Notes section and references from one note to another.
  Note destinations are not bookmarks.

Footnote names are literal source identifiers. Names such as `fmd-fn-1` and
`fmd-fn-evidence` follow the same numbering and preservation rules as any other
name, including unreferenced definitions and text that already starts with a
superscript. Internal preparation state is kept separately from the source.
HTML and EPUB retain those literal names in their anchor IDs and encode them
when generating links: a note named `evidence%41` links to
`#fn-evidence%2541`, keeping it distinct from a note named `evidenceA`.

## Continue long notes across pages

Enable `--pdf-split-footnotes` to keep long notes in the page-foot flow
instead of moving them into the trailing Notes section:

```sh
fmd report.md --to pdf --pdf-split-footnotes --out report.pdf
fmd book ./manual --to pdf --pdf-split-footnotes --out manual.pdf
```

The first fragment stays on its first citation's page. Remaining measured lines
continue at later page feet under the repeated separator rule. Pending notes
can create note-only pages after the document body; these pages participate in
running folios, total page counts, destinations, and verification. Every source
line belongs to the same logical note across its fragments, and the citation
still links to the first fragment. `--pdf-footnote-backlinks` can be combined
with this mode.

Every fragment of a continued prose paragraph retains at least two measured
rows, including its first citation-page fragment and intermediate note-only
pages. Two- and three-row paragraphs stay whole; a source paragraph containing
only one row remains valid on its own. These limits follow paragraph ownership,
so adjacent short paragraphs are not combined into one indivisible note.
An actual intra-word hyphen break also stays with the following row; literal
hyphens in source text do not create that bond. The same rules apply in greedy,
optimal and strict continuation, with or without a baseline grid.

The first fragment may exceed the preferred note share to retain these keeps.
An older pending note waits for enough space for its complete next minimum;
it does not spend a small leftover allowance on a single prose row. Admission
checks the measured minimum at every possible continuation start, including
final grid clearance. If a mandatory fragment cannot fit or its first fragment
cannot share a page with the citing row, the complete source note retains the
existing full-size endnote fallback.

Continuation supports paragraphs with styled text, inline code, inline
mathematics, images mixed with prose, and ordinary links, as well as ordinary
fenced or indented code, tables, headings, definition lists,
ordered/unordered/task lists, and blockquotes (including alerts). Standalone
figures, display equations and compiled diagrams can participate as indivisible
measured rows; image galleries may continue between their complete figures.
Lists and quotations can nest, and code blocks can appear inside them. Fragments
retain syntax highlighting, source line numbers, list labels, indentation,
quotation bars, code backgrounds, links and logical note ownership. Code and
quotation decorations reserve their own space at fragment boundaries. Generated
note labels, list markers on their own row, and alert titles stay with the first
content row they introduce.

Section headings retain their source level, links and logical note ownership.
A wrapped title and its H1/H2 underline stay together with the first following
content row, including a table's complete header and first logical data row.
The association follows source quotation and list-item ownership: a heading at
the end of one item does not capture its sibling, and a heading at the end of a
nested quotation does not capture text outside that quotation. A heading can
introduce nested content in its own scope. The generated note label stays with
a first heading and its subject, so the first fragment begins on the citation's
page. If this mandatory group cannot fit, the complete note keeps its existing
endnote fallback.

Definition lists retain all of an item's terms, including wrapped terms and
aliases, with the first measured line of their first description. The rest of
a long description and later definitions can continue on following pages.
Terms keep their bold styling and descriptions keep their indentation inside
ordinary notes, quotations and list items. These keeps follow explicit source
metadata; ordinary bold or indented prose does not become a definition term.
The first painted definition content owns a generated note label even when a
caller-built AST omits terms or descriptions. An empty item does not capture
an adjacent item. If the required term-and-description group cannot fit, the
complete note retains its ordinary endnote fallback. Markdown definition lists
use the extended grammar (`--profile gfm-plus`); an explicit CommonMark/GFM
profile retains its existing literal-prose behavior.

Inline formulas and images stay indivisible within their measured text rows.
Continuation retains their fitted dimensions, formula source, image alternative
text, links, and Formula/Figure tags inside the same logical note. Actual object
ascent and descent contribute to fragment boundaries, keeping the first and
last row inside the note region. Missing images and unsupported inline math
retain their ordinary visible fallback and diagnostics. A row too tall for a
note-only page keeps the complete note in the endnote fallback.

Tables continue between complete logical rows. A wrapped cell stays with the
other cells in its row, and each table fragment repeats the original measured
header and separator above its first data row. The initial header stays with
the first complete row; the closing rule stays with the last row. Repeated
header paint is a pagination artifact, so the logical note contains one table
with one set of source-owned header and data cells. Table padding, alternating
row shading, financial footing rules, inline formulas, images and links retain
their measured geometry, including inside lists and quotations.

Admission includes the full repeated header and an atomic data row. If that
unit cannot fit on a note-only page, the complete note retains its ordinary
endnote fallback. The same fallback applies when the first header, row and
note label cannot fit with the citing body line. No rows are clipped, shrunk
to satisfy a page, or partially moved into a separate note.

Standalone objects keep their measured dimensions, image bytes or vector paths,
alternative text, formula source, links and Figure/Formula ownership within the
same logical note. Continuation does not shrink an object to fit a fragment. A
first object stays with its generated note label on the citation's page, even
when that required group exceeds the preferred 40% note share. Figures in list
items retain their ordinary marker size, and completing a figure does not bind
unrelated following prose. Quotation backgrounds and actual marker ink are
included when admitting fragment boundaries. Missing or invalid image assets
and unsupported display equations retain their complete visible text fallback;
a separate generated note label stays with its first fallback row.

Notes containing generated contents, raw HTML blocks, thematic breaks or
explicit page breaks retain the full-fidelity endnote fallback when they cannot
fit as an ordinary page note. Unreferenced notes remain endnotes. A measured row
or a required label-and-content group that cannot fit on a note-only page also
sends its complete note to that fallback. The same complete fallback applies
when the first group and its citing body line cannot fit together.

The continued-note pager also reserves the final body row's painted depth,
including full-size fallback endnotes that share the document with admitted
page-foot notes. Citation admission, repeated-header replay, exact planning and
painting use the same body-ink guard, including inline formula and image depth.
Font sizes and real note destinations are preserved; grid endnotes retain their
existing shared clearance.

Continuation supports greedy, optimal and strict pagination with an optional
baseline grid, for example:

```sh
fmd report.md --to pdf --pdf-split-footnotes --pdf-strict-pagination \
  --pdf-baseline-grid-pt 13.333 --out report.pdf
```

Body text, note fragments and repeated table headers share the final document
grid. Notes are admitted after shared font and object clearance has been
measured; a required heading, label or complete table row that no longer fits
keeps the complete endnote fallback. Fractional grid heights and note-only page
placement use fixed-point arithmetic, retaining the grid phase through long
continuations. Running margin bands keep their independent geometry.

With `--pdf-optimal-pagination`, the exact planner chooses body page boundaries
while carrying each pending note's remaining fragments into the next page. Its
exactness is defined over a fixed note-allocation policy:

- The preferred note-region budget is 40% of usable page height, capped by the
  space remaining after the candidate body fragment.
- Every newly cited note receives its first legal mandatory fragment on that page,
  satisfying both semantic keeps and paragraph split minima.
  These first fragments may exceed the preferred share when the body and complete
  note region still fit together.
- Remaining space extends older pending notes in first-in, first-out order,
  followed by the newly cited notes. Repeated headers and semantic keeps count
  toward the measured fragment size.
- After the body ends, pending notes can use the full usable height of note-only
  pages. Those physical pages contribute to page costs and final page totals.

The search optimizes body boundaries under this policy; it does not explore all
possible allocations of note lines to pages. Exact planning retains the hard
body rules, including two-line widow/orphan minima and heading, caption, list,
definition-term and table keeps. Continued-note prose also obeys two-line
widow/orphan minima: a split paragraph contributes at least two measured rows
on each page, including intermediate fragments, and leaves at least two rows
for its final fragment. Whole one-line paragraphs remain legal; a three-line
paragraph stays together. Existing semantic keeps and intra-word hyphen bonds
still apply, including headings, labels, definition terms and complete table
rows. The exact bridge validates each complete source paragraph's row ownership
before searching; incomplete topology produces a typed failure.

The allocator chooses the longest legal fragment that fits its current budget;
odd splits such as 3 + 2 or 3 + 3 remain available. It never commits a four-row
fragment from a five-row remainder and strands the final row. When a growing
fragment crosses a decorated seam, a smaller ending clearance can make a later
legal endpoint fit even if an earlier endpoint was too tall. The search accounts
for that changing clearance rather than stopping at a temporary overflow.
These rules cover note-only tails and baseline grids.
`--pdf-strict-pagination` requires a successful exact plan and
returns a typed error for an impossible layout or an exhausted search budget.
Best-effort optimal mode first tries a narrowly scoped measured recovery when a
body heading or short-introduction chain cannot fit with its subject even on a
page without notes. Only those impossible body keeps become finite penalties;
the continuation allocator, note paragraph minima and final physical allocation
checks remain unchanged. This retry shares the failed search's node, work and
retained-range budgets. Success reports `relaxed_height` with the original
infeasibility, never an exact plan. An otherwise fitting body chain made
infeasible only by notes is outside this recovery policy. Other failures use the
note-aware greedy fallback, which also retains continued-note keeps and
paragraph minima without claiming exact body pagination.

Documents with continued notes also participate in bounded joint paragraph and
page selection. The planner evaluates every admitted combination of measured
body paragraph shapes with the same continuation policy, including the cost of
note-only tails, then minimizes page costs plus paragraph line-breaking
demerits. Alternative shapes must preserve the complete citation sequence,
inline objects, list/quotation ownership and baseline-grid clearance. Note
bodies retain their measured shapes.

This optional search admits at most 1,024 complete shape combinations and
1,000,000 materialized rows across those combinations. All attempts, including
infeasible ones, share the existing solver work, node and retained-range budgets.
It reports `PdfParagraphVariantStatus::Planned` only after completing the search;
a refusal retains the original body shapes and reports `Rejected` with
`paragraph_pagination_limited`. Strict mode still requires exact page boundaries
for those final shapes. No partial search is presented as an optimal selection.
See [joint pagination](JOINT_PAGINATION.md) for the typed report and strict-mode
contract.

The option is off by default. `fmd config set pdf_split_footnotes true` supplies
a persistent default, and `--pdf-split-footnotes=false` overrides it for one
render, watch, batch or book invocation. Rust callers set
`PdfOptions::split_footnotes` or `WasmRenderOptions::split_footnotes`. Browser
PDF options and the MCP PDF routes use `splitFootnotes: true`; retained browser
books also accept the typography token `split-footnotes`. Browser and saved
offline exports require a matching rebuilt WASM package. An older token parser
must reject the request instead of silently omitting continuation.

## Return to a citation

Enable `--pdf-footnote-backlinks` to make the existing superscript label at the
start of each note return to that note's first linked citation. The label
keeps its normal colour and typography; no arrow, extra text or line is added.
The option is off by default, preserving existing PDF output.

The native flag works with render, watch, batch and book PDF output. Set a
persistent default with `fmd config set pdf_footnote_backlinks true`; pass
`--pdf-footnote-backlinks=false` to override that default for one invocation.
Rust callers set `PdfOptions::footnote_backlinks` or
`WasmRenderOptions::footnote_backlinks` to `true`. JavaScript document, book
and interactive export options use `footnoteBacklinks: true`, as does the MCP
`fmd.render_pdf` tool.

Browser hosts need a matching rebuilt JavaScript/WASM package whose native
typography parser accepts `footnote-backlinks`. Older bindings or token parsers
reject an explicit backlink request; they do not retry without return links.
Omitting the option or setting `footnoteBacklinks: false` preserves the existing
browser ABI. Saved offline workspaces carry the option with their captured
runtime, so their embedded package must support the token too.

Return destinations use the actual final page and line position after
pagination, fitting and TOC insertion. A repeated citation returns to the
first citation in the document body. A note referenced only from another note
returns to its first citation in note-number order. Body citations take
precedence even when an earlier page-bottom note also cites that definition.
Repeated table headers return to the first painted occurrence. The same
rules apply to full notes moved into the trailing Notes section and to PDF/A
output. Unreferenced notes retain their plain labels and have no return link.

PDF book links can also address the HTML-compatible citation anchors, such as
`chapter.md#fnref-1`, without enabling automatic return labels. These numbers
follow each chapter's first-use order; the merged book's global note numbers
do not change the meaning of a source link. Links to `chapter.md#fn-label`
still address the note itself. Both forms bind to actual rendered destinations,
including note-to-note citations and endnote fallback. Missing or ambiguous
anchors remain unresolved, and a heading that merely starts with `fnref-`
remains a heading.

A citation nested inside an ordinary link is printed without a second,
nested link. Return navigation uses the first citation with its own rendered
note link; it does not invent a destination for a missing citation.

## Endnotes instead

Hosts that want every note in a trailing Notes section prepare the document
first: `render_pdf_document(&doc.with_endnotes(), &opts)`. The SVG renderer
always uses endnotes. PDF books use the same page-bottom rules as ordinary
PDF documents, including when chapters contain local navigation links. Each
chapter keeps its own footnote-ID scope; repeated labels in different chapters
cannot replace one another. Chapter and heading links bind to actual emitted
source destinations, so headings inside notes remain addressable after a note
moves to a page foot or to the trailing Notes section.

## Limits

- For indivisible page notes, `--pdf-optimal-pagination` reserves each
  note's complete body with its first citing line and one shared separator per page
  containing notes. Several citing lines on the same page do not reserve extra
  separators. If the exact planner cannot plan a document, it reports that
  outcome and paginates greedily (the legacy fallback planner does not model
  note space). With `--pdf-strict-pagination`, it returns an error instead of
  falling back.
- With `--pdf-split-footnotes`, exact planning instead carries pending fragments
  across physical pages under the fixed allocation policy above. Its bounded
  search can report infeasibility or resource exhaustion; strict mode refuses
  either outcome. Admitted body paragraph alternatives participate in bounded
  complete selection with continued notes; a refused optional search retains
  baseline shapes and reports its limitation.
- By default, notes placed at a page foot are indivisible. Notes that exceed
  the available space print as endnotes, where ordinary block pagination can span pages.
  Their complete text, block structure, numbering, and link destinations are
  retained.

## Tests

`tests/pdf_footnote_continuation_test.rs` independently reads emitted text,
geometry, links and page objects. It checks two-row paragraph fragments at
tight citation-page and note-only boundaries, complete short paragraphs, and
chosen intra-word hyphens that remain on the same page as their continuation.
Its note-policy fixtures run greedy and strict pagination with natural and
grid-based row measurements.
The file also checks text-note continuation, source-line
conservation, tail pages, book note scope, running folios, shared browser-core
output, emitter parity, and exact/strict continuation with and without a baseline
grid. Exact-policy fixtures cover repeated citations, multiple pending notes,
note-only tails, verification coordinates, final page totals, printed book
contents and typed strict refusals for impossible body keeps. Its table fixtures
check wrapped-row atomicity, repeated header artifacts, complete logical cell
ownership, quoted tables with literal padding, and the unchanged full-note
fallback for oversized rows and headers. Sectioned-note fixtures inspect
wrapped headings and underline paint, first-subject keeps, source-level tags
under the logical Note, late-heading link destinations, sibling-item boundaries,
and complete endnote fallback for an impossible kept group. Their geometry
checks identify body text by fixture content rather than font size, because
note headings can be larger than ordinary body prose. Definition-list fixtures
assert the parsed GFM-plus structure, multiple/wrapped-term keeps, continuing
descriptions, nested quote/list ownership, tight-page prefixes with missing
terms or descriptions, empty-item boundaries, and complete impossible-group
fallback. A bold-prose negative control checks that source term authority does
not leak into ordinary paragraphs.

`tests/pdf_footnote_inline_objects_test.rs` decodes emitted glyph maps, vector
paths, image transforms, annotation rectangles and structure ancestry to check
inline formulas and linked images across continuation boundaries, including
complete table cells. Its standalone-object cases check first-label keeps,
whole gallery members, equations and diagrams, ordinary nested list markers,
actual transformed drawing bounds, preserved source order and one logical note.
Missing/invalid assets and unsupported equations keep their visible fallback
with the first label under a tight citation-page budget. Verification page counts
and monolithic/chunked output use the same physical pages. Exact-paint comparisons retain the existing short-figure behavior and
complete oversized-object, oversized-row and unreferenced-note fallback.

`tests/pdf_page_footnotes_test.rs` pins placement (every note on its
reference's page, below the body, smaller than body text), linking without
bookmarks, the endnote fallbacks, emitter determinism and placement under
optimal pagination. `tests/pdf_footnote_fidelity_test.rs` proves no note
block is discarded on any PDF entrypoint.
`tests/pdf_footnote_figures_test.rs` checks first-image notes, linked and styled
figures, galleries, tall-note fallback, explicit endnotes and the unchanged
inline-prose case. It compares emitted Figure bounds with decoded drawing
matrices and checks the note label and both navigation directions.
`tests/pdf_footnote_source_identity.rs` checks author-controlled note names,
rich unreferenced bodies, authored superscripts, strict baseline-grid output,
and book navigation across the source-document APIs.
The page-footnote tests also cover several large notes cited on one line,
fallback destinations in the emitted PDF, note-to-note cycles, nonparagraph
endnotes, and byte parity with the ordinary-note PDF captured before these fixes.

`tests/pdf_navigation_test.rs` also checks emitted PDF books with and without
chapter links, repeated note labels, note headings interleaved with body
headings, nested alerts/lists, PDF/A, TOC and tall-note fallback. It independently
reads xref/page objects, annotation rectangles, font character maps and page
streams to verify note placement and the destination of each visible link.
Its return-navigation fixtures also cover first-use identity when paint order
differs, repeated table headers, cycles, actual multipage endnotes, unchanged
text geometry, emitter determinism and chapter-scoped `fnref-N` targets.
`tests/book_pdf_footnote_links.rs` keeps missing and ambiguous citation anchors
from capturing unrelated destinations.

`tests/book_browser_footnote_profile.rs` drives the production Rust `FmdBook`
API through repeated enable/reset cycles, comparing actual PDF bytes with
direct native book exports and preserving source identity. Run it with
`cargo test --no-default-features --features wasm-book --test book_browser_footnote_profile`.

The browser adapter regressions cover root/book exports, worker and Flow
transport, retained-output caching, and offline/source-project round trips with
explicit native binding doubles and real Node workers. They verify option
ownership and forwarding; the Rust suites above inspect emitted PDF navigation.
These adapter tests do not execute a newly generated WASM engine.
