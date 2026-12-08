# Joint paragraph-variant and page planning

## PDF rendering

Default PDF pagination keeps a heading's wrapped text and H1/H2 underline on
the same page whenever a fitting alternative exists. Short sections no longer
make a break inside the title look preferable to a break after their content.
Explicit page breaks take precedence. A heading taller than the page can still
split so its complete text remains visible and pagination makes progress.
Finishing a complete figure also satisfies the nearby heading's keep, even
though a diagram or image occupies only one layout row. A fitting heading and
figure can therefore use the space below an introduction without shrinking the
figure or reserving a sparse introduction page. This exception requires the end
of a measured image group; definition terms, incomplete body paragraphs and
decoration retain their existing protection. Page-note reservations and all
independent caption, list, table and widow/orphan rules still apply.

For fenced and indented code, body pagination prefers a page break between
source lines. A wrapped statement can move to the next page with its line
number, highlighting and hanging indent intact. An individual source line
taller than the printable area can still continue across pages at its original
font size. This preference also applies when optimal or strict pagination is
requested.

`fmd input.md --to pdf --pdf-optimal-pagination` (or
`PdfOptions::optimal_pagination = true`) now considers alternative paragraph
shapes as well as page boundaries. The normal paragraph layout remains one
choice. The existing Knuth–Plass candidate generator can offer layouts with one
fewer or one additional line **at the same text width and font size**. Each
alternative must satisfy its ordinary line-fit constraints; page packing does
not license an overfull line or scale down the text.

The mixed-height planner, `pagination::height::plan_blocks`, combines the actual
line-breaking demerits with page costs and existing pagination constraints.
Shorter paragraphs can therefore avoid an extra page, while an alternative with
poor word spacing can cost more than the page it would save. There is no fixed
preference for the shortest shape.

Selection happens after block layout has finalized paragraph spacing and forced
chapter breaks. The selected positioned text segments become the input to PDF
emission, TOC page-number convergence, page-budget fitting, and text verification.
Links and inline styles stay attached to their original text. A substitution is
accepted only when the existing page planner reproduces the selected page
boundaries from those final lines. Both streaming and monolithic PDF emission use
that same result.

Before pagination, table cells, TOC titles and emergency prose wrapping also
check their final joined glyph runs against their containing width. Positive
kerning can make a joined run wider than the sum of separately measured words
or characters, including in the bundled serif face. Only overflowing rows are
refitted; their source, font sizes, styles, links and footnote identities stay
intact. Formula and image boxes and the supported Latin base/combining-mark
clusters stay indivisible. A single cluster wider than the whole measure keeps
its source and size under the existing emergency policy. Already-fitting rows
retain their output, and pagination accounts for any additional repaired rows.

Exact and strict page planning also honor explicit page breaks after headings.
The inferred keep with the next block stops when the heading's list item or
quotation ends; a sibling item or content outside that quotation is not its
subject. Nested content within the same source ancestors still satisfies the
keep. The title and its underline remain indivisible, and an impossible
same-scope heading/subject group still produces the existing strict refusal.
Generated Notes also start a separate section, while their heading keeps the
first note. An authored heading called Notes retains ordinary heading rules.

### Current admission limits

The integration offers alternatives for ordinary, blockquoted and list paragraphs,
with at least two physical lines in both the baseline and every offered shape.
An ordinary four-line paragraph can reflow to three lines at its original
type size. A paragraph introducing a figure, table, code block or child list
in the same source container retains its original side of the three-line
caption threshold so this change cannot create or discard a keep. Immediately
after a heading, the planner skips reflow between a two-row shape and a longer
shape because its three-row lookback can still price that heading at the
following boundary.
List alternatives also retain at least three visible rows, so a replacement cannot
change the final-short-item penalty. This preserves the existing context-sensitive
rules for short captions, heading followers, and final list items. Other blocks
still participate in page planning at their existing measured shape.

Leading list paragraphs retain exactly one bullet, ordered number or task checkbox.
Fitting lists use their original hanging gutter; when the gutter would exhaust
the body measure, the complete marker occupies its own row above the content
([PDF list layout](PDF_LIST_LAYOUT.md)). Loose continuation paragraphs do not
acquire a second label. Every replacement retains the complete nested list and blockquote
ancestry for tagged PDF, the first-line list-start flag, finalized spacing and
forced chapter boundaries. Ordered markers continue beyond `u64::MAX` for
caller-constructed ASTs instead of wrapping or panicking. Paragraphs with
inconsistent container ownership are not replaced.

Inline images and text- or display-style inline formulas participate as complete,
measured boxes. Each candidate must retain the exact ordered sequence of objects,
including their source or image destination, containing-width cap, nominal font
size, links and styling. Only placement and surrounding justification spacing may
change. Object outlines and image dimensions keep their original scale; a shorter
line count is never obtained by shrinking an object or the surrounding text.

Every shape contributes its actual per-line heights, including tall or deep
formulas and images. With a baseline grid, a candidate that would require more
ink clearance or bottom protection than the finalized document already reserves
is rejected. The original shape stays available, so optional optimization cannot
turn a valid grid layout into an overlap or a margin error. Nested list and quote
ownership, tagged Formula/Figure children and their annotations follow the
selected measured segments.

An object-bearing paragraph retains its baseline shape when its effective
microtypography policy enables glyph expansion or contraction. Inline objects
and neighboring words on those lines do not use text scaling, so shrinking a
box's advance could otherwise overlap its unchanged painted content. Ordinary
text paragraphs and protrusion-only policies remain eligible; the restriction
uses the actual paragraph policy, including list-specific behavior.

Prepared numbered indivisible page notes participate with
their unchanged measured bodies reserved at each alternative's first citation;
a candidate cannot lose or reorder citations. All first citations assigned to a
physical page share one separator reservation, matching the emitted page foot.
The separator is charged again only on another page with notes, so citing several
different notes on different lines does not invent additional separator space or
make a physically fitting strict layout infeasible. Legacy unprepared footnote
definitions retain baseline shapes. Pareto line breaking can offer alternate
line counts at the original measure. The page planner scores them with the same
sum of spacing and hyphenation costs used to choose the Pareto baseline.
Gradual spacing and river penalties need additional information about the
preceding line. Enabling either keeps the baseline paragraph shapes and still
runs the optimal page planner with footnote reservations and repeated headers.

Candidate generation is capped at 1,024 paragraph items and 16,384 retained
alternative lines per layout pass, in addition to the candidate generator's
state-cell bound and the page planner's existing work budgets. Each attempted
search also consumes a document-wide work allowance: the conservative estimate
`items² × (baseline lines + 2)` is charged before searching, with a total cap of
67,108,864 per layout pass. Attempts that produce no usable alternatives still
consume that allowance. Reaching a bound keeps the original measured paragraph.
An infeasible or exhausted joint search keeps the complete original layout and
its existing pagination fallback.
Default PDF rendering, without `optimal_pagination`, does not collect or select
alternative paragraph shapes.

### Exact body pagination with continued notes

`--pdf-split-footnotes` can be combined with optimal or strict pagination and an
optional baseline grid. For documents containing actual continued notes, the
planner searches body boundaries while carrying the remaining note fragments
as part of its state. Different pending
fragments at the same body position can lead to different later pages, so their
costs and physical-page continuations remain distinct during the search.

The exact claim uses a fixed note-allocation policy. The preferred note-region
budget is 40% of usable page height, capped by the space left after the candidate
body fragment. Every new citation first reserves its note's mandatory first
fragment. Those fragments may exceed the preferred share if the body and complete
note region fit. Remaining space extends older pending notes in FIFO order,
then newly cited notes. After the body ends, note-only tail pages can use the full
usable page height. Their costs and page totals participate in the plan.
The allocator determines note split positions; the exact search optimizes body
boundaries under that policy.

Hard body constraints, including two-line widow/orphan minima, heading and
caption keeps, definition-term keeps, table-row atomicity and explicit breaks,
remain in force. Continued-note prose also requires two measured rows on each
side of a split and in every intermediate fragment; a cut must leave at least
two rows for the remaining paragraph tail. Complete one-line paragraphs stay
legal, and three-line paragraphs stay whole. Existing note keeps, including
headings and their subjects, definition introductions, complete table rows,
repeated headers and intra-word hyphen bonds, remain in force.

The exact bridge retains complete source paragraph ranges and validates their
row ownership alongside semantic break boundaries and continuation-start
minima. Mandatory first fragments advance to the first legal endpoint; extension
chooses the longest legal fit under the fixed budget, including later endpoints
whose ending clearance is smaller. The emitted PDF, verification, book contents,
running totals and both emission modes replay the same physical page plan. An
optional baseline grid still shares its phase between body and note text. The
greedy continuation path also preserves the published note-prose minima and
semantic keeps; exact planning additionally enforces its hard body constraints.

The search is bounded. An impossible plan or exhausted budget produces the
existing typed pagination failure: strict mode returns it, while best-effort
optimal mode reports it and uses note-aware greedy continuation. Default greedy
continuation uses the same note paragraph minima and semantic keeps. A note
whose mandatory continuation minima cannot fit retains the complete endnote
fallback during admission; an infeasible exact body plan is still reported as
a pagination failure rather than silently relaxing those body constraints.

The same eligible body paragraph alternatives participate in a bounded exact
selection. Each complete combination is flattened with the unchanged measured
note region, then first citations are rescanned and the continuation planner
evaluates the complete physical pages. Selection minimizes the sum of paragraph
line-breaking demerits and page costs, including note-only tails. No whole-note
reservation approximation is used. Citations cannot disappear, reorder or
change targets, and finalized alternatives retain inline objects, nested list
and quotation ownership, explicit breaks, and grid clearance.

The selector preflights at most 1,024 complete combinations and 1,000,000 total
materialized rows. Searches share aggregate limits of 8,000,000 work operations,
1,000,000 nodes, and 1,000,000 retained ranges; an infeasible candidate consumes
its measured budget too. `Planned` means every admitted combination was
evaluated. A limit, invalid plan or unsuccessful complete search retains the
original measured layout atomically and reports `Rejected` with its typed
failure. `paragraph_pagination_limited` then describes that optional restriction,
even when the final body-boundary report is successful `ExactHeight`. This does
not weaken strict page-boundary guarantees. No candidate is installed merely
because it was the best among an unfinished prefix of the search.

The chosen flattened layout is already the input to the certified physical
planner; final counting, painting and verification use that same deterministic
planner without translating a separate paragraph-fragment plan. Note bodies
keep their measured shapes, and the fixed note-allocation policy still defines
the exactness scope. Enabling continuation without actual continued notes uses
the existing mixed-height joint planner. See
[PDF footnotes](PDF_FOOTNOTES.md) for supported note blocks and fallback rules.

### Pagination reports and fallback diagnostics

`render_pdf_reported(source, &options)` returns the PDF bytes with a typed
`PdfPaginationReport`. For parsed documents and explicit chunked/monolithic
emission, use `render_pdf_document_reported(&doc, &options, emit_options)`.
The report comes from the same final fitted layout and page plan as those bytes;
it does not enable timing instrumentation or alter the PDF.

`page_breaks.strategy` is `ExactHeight`, `RelaxedHeight`, `Legacy`, or `Greedy`.
`page_breaks.fallback` preserves the actual solver failure, including the named
resource budget or infeasible block index. The legacy fallback uses soft
widow/orphan/keep costs and guarantees progress. If the exact planner exhausts
its search budget, best-effort rendering uses local greedy pagination. When page-foot notes need
a fallback, the renderer uses the note-aware greedy pager because the legacy DP
cannot reserve footnote space. These fallbacks remain successful renders, but
they do not establish the exact planner's hard guarantees.

Before choosing those broad fallbacks, non-strict optimal rendering can recover
a page plan when a heading or short introduction cannot fit with its subject.
A measured introduction of up to three lines can introduce a figure, table,
code block, or child list in the same source container. The planner compares
the chain of headings and introductions with the smallest legal first
fragment of the subject. For a figure this is the whole figure. For a paragraph
it includes the rows needed to satisfy widow and orphan rules. For a table it
includes the header and any rows that must stay with it.
The planner groups adjacent introductions and the subject’s first legal
fragment wherever an independent hard association forbids a break. Each
group must fit on its own, including the note separator when it has a
reservation. The planner packs consecutive groups until the next whole group
would exceed a page. At that boundary, only the preceding introduction’s keep
becomes a finite, high-cost preference. Heading and introduction interiors, other keeps,
explicit breaks, hard widow/orphan minima, baseline-grid heights and page-foot reservations
retain the original planner's rules. The artwork and font sizes are unchanged.

Successful recovery reports `RelaxedHeight` (`relaxed_height` in JSON), retains
the original `infeasible` reason, and returns false from `is_exact()`. Its
`pagination_infeasible` warning describes the relaxed keep.
Strict requests still return the original typed error. Continued-note layouts
include the separator once and the mandatory opening rows of notes first
cited inside the measured chain. Those rows must appear on the citation page.
Optional note rows, ending ink guards that can change with extension, and
pending continuations contribute no weight to the impossibility test.
The continuation planner places every mandatory first fragment, preserves FIFO
continuations and note widow/orphan rules, and certifies the final body/note
allocation. Its one retry shares the original
search's node, work and retained-range budgets.
Other failure kinds and unsuccessful recovery retain their existing behavior.
Optional paragraph alternatives still use the hard
original constraints and report their result separately. A recovered plan
cannot satisfy a fit-to-pages requirement that needs exact page boundaries.

Heading and short-caption preferences respect their source containers in every
pagination mode. A closing heading or caption inside a quotation or list item
does not bind unrelated content outside it or in a sibling item. Explicit page
breaks and the generated Notes section also end those inferred associations.
Headings still introduce nested content within their own source scope.

A list label that occupies its own measured row stays with the first body row
in that item, including a leading heading, quotation or nested list. Wrapped
labels retain the same association. Default pagination treats the bond as a
strong preference; exact pagination makes it a hard constraint and strict mode
returns typed infeasibility if the label and required body fragment cannot fit
together. Empty items and explicit page breaks do not acquire a bond to unrelated
content.

Definition-list terms and aliases likewise stay with their item's first legal
description fragment. Wrapped terms remain whole, while a long description may
continue on later pages under the ordinary widow/orphan rules. The association
comes from the definition-list source, so bold paragraphs and term-only items
do not capture following content. Paragraph alternatives retain the same term
ownership. Exact pagination enforces these keeps; an impossible group produces
typed infeasibility in strict mode, or an explicit best-effort fallback that
preserves the complete text. Default pagination uses the same strong preference.

The separate `paragraph_variants` report records admitted searches, offered and
selected alternatives, typography-mode restrictions, item/retained-line/work/
state-cell limits, and rejected joint searches. Exact page breaks for the final
measured lines do not imply that every paragraph layout was explored. Counts
refer to the final layout pass, excluding earlier TOC passes and fit probes.

`render_pdf_with_diagnostics(source, &options)` returns `PdfRenderOutput` with
the emitted `bytes`, `pagination` report and fidelity `warnings`. The
parsed-document form is
`render_pdf_document_with_diagnostics(&doc, &options, pdf_a, emit_options)`.
It supports ordinary PDF, PDF/A and both emission modes without changing their
bytes. Existing report-only and bytes-only APIs retain their original behavior.

Warnings include `pagination_infeasible`, `pagination_budget_exceeded`, or
another typed failure code when exact page planning falls back, and
`paragraph_pagination_limited` when paragraph choices were restricted. They use
the actual final page plan, loaded fonts and fitted lines from that render,
including profile selection, footnote preparation and ordinary links to notes.
Native render/watch/batch surface them on stderr (JSONL with `--json`), and
browser/WASM PDF and PDF/A output includes the corresponding diagnostics.
These exports no longer repeat fitting or layout to predict their warnings.

The standalone `render_warnings` API remains available for source inspection
without producing PDF bytes. Its optional pagination/math preflight is separate
from a completed render; use the diagnostic render result when publishing output.

### Require the supported hard pagination rules

Use `--pdf-strict-pagination` when an export must either honor the exact
planner's supported hard rules or fail. The flag applies to native render,
watch, batch and book PDF output. It implies `--pdf-optimal-pagination`:

```sh
fmd report.md --to pdf --pdf-strict-pagination --out report.pdf
fmd config set pdf_strict_pagination true
fmd report.md --to pdf --pdf-strict-pagination=false --out draft.pdf
```

The equivalent core option is `PdfOptions::strict_pagination = true`. A successful
strict render uses exactly the same PDF bytes as a successful best-effort exact
render with the same measured layout. If the final exact page plan fails,
rendering returns `RenderError::Pagination(PdfPaginationFailure)` before PDF
object emission. Ordinary, reported, profiled, PDF/A, chunked and monolithic
entry points share that decision. Native file exports render before replacing
their destination, so a refusal preserves the last successful PDF.

The contract covers hard constraints over the final measured body lines:
two-line minima on split ordinary paragraphs, heading keep-together and
keep-with-next, short-caption/list-introduction keeps, forced page breaks, and
forbidden splits inside wrapped table rows, between a table header and its
first row, between the final data row and its closing rule, or at protected
hyphen breaks.

A complete paragraph of one to three measured lines immediately before a
figure, table, code block, or list stays together with that subject's first
legal fragment. The rest of a long subject can continue on later pages: a table
keeps its header and first complete row, and a split list paragraph still obeys
its two-line minima. The association is inferred only within the same quote
and list item; an introduction may enter its own child list. It does not cross
sibling items, quote boundaries, or the start of another prepared note. An
explicit chapter/page break takes precedence over an inferred caption keep.
Longer paragraphs and ordinary
paragraph-to-paragraph boundaries retain their existing rules.

When the whole caption and the smallest legal subject fragment cannot fit on
one page, strict rendering returns typed infeasibility. Optimal best-effort
rendering reports the fallback and preserves all content. No implicit font
shrinking or margin changes make an impossible kept group appear feasible.

Hyphen protection follows an actual selected intra-word break, including
dictionary hyphenation and a wrapped compound word. A literal `-` in a table
cell, at the end of a code line, or before a Markdown hard line break does not
make the following lines inseparable.
The planned emitters preserve those certified body boundaries. Repeated table
headers and first-cited page notes participate in the planner's reservations;
an enabled baseline grid retains its separate placed-row and ink validation.

Strict mode does not require every possible paragraph shape to be explored.
Optional paragraph-candidate limits, unsupported typography combinations and
rejected alternatives can retain the original measured shape as long as its
final page plan satisfies the hard rules. It also does not turn soft layout
preferences into requirements or assert universal glyph-ink containment.
Page fitting remains opt-in and bounded: with `fit_to_pages`, candidates whose
page count relies on a weaker fallback cannot satisfy the fit target. Without
an explicit fitting request, strictness does not change font sizes or margins.

Rust callers retain the original solver error through pattern matching and the
`Error::source()` chain. `RenderError::code()` distinguishes
`pagination_infeasible`, `pagination_budget_exceeded`,
`pagination_invalid_input`, `pagination_cost_overflow` and
`pagination_invalid_plan`. An impossible layout and an exhausted search budget
are therefore different outcomes. Best-effort rendering remains the default;
rendering without an optimal request retains its existing output and the
fallback warning codes are unchanged.

The emitted-page regressions in `tests/pdf_keep_pagination_test.rs` decode the
PDF's own font maps and painted glyphs. They cover caption relocation, long
subject continuations, oversized groups, nested ownership, forced breaks and
native/WASM and chunked/monolithic agreement. Run them with
`cargo test --test pdf_keep_pagination_test`.

Browser callers can supply `{ strictPagination: true }` to PDF rendering,
DocumentWorker, Flow PDF export and book options, or include `strict-pagination`
in a book's existing typography string. Rust browser hosts use
`WasmRenderOptions::strict_pagination`. These choices travel through the existing
typography ABI without changing positional binding signatures. Strict failures
become JavaScript errors with the corresponding uppercase `PAGINATION_*` code;
the original reason is retained by the native error envelope. Older packages
that cannot honor the option reject it. Retained book exports include strictness
in their existing canonical typography cache key.

### A measured PDF regression

The fixed prose fixture in `src/pdf/joint_pagination_tests.rs` uses the bundled
fonts at the normal 11 pt body size, a 440 pt content width, and a 196 pt content
height (a 512 × 268 pt page with 36 pt margins). Its ordinary measured paragraph
has 14 lines and needs two pages when the planner respects the paragraph's final
gap and two-line widow/orphan minima. A feasible 13-line alternative fits on one
page, with the same width and font size. Its extra line-breaking cost is 13,455,
less than the planner's existing 50,000 cost for an additional page.

This is a specific example, not a promise that every document becomes shorter.
A second fixture offers a much more expensive shorter shape and retains its
original paragraph. The tests also exercise links and tagged text after an
actual substitution, unchanged font size when fitting to one page, forced
chapter boundaries, repeated paragraphs, and TOC numbers matching emitted
heading destinations. Default and unsupported-mode cases compare emitted bytes
with the original measured layout. Run these regressions with
`cargo test --lib joint_pagination`.

The corresponding list fixture adds its 19 pt hanging gutter to the same 440 pt
text measure and uses a 197 pt body height. The list's final spacing is 8 pt;
13 lines fit while the original 14-line paragraph needs two pages. The source
text, 11 pt font, marker and hanging indent remain unchanged. Integration tests
in `tests/pdf_list_joint_pagination_test.rs` inspect emitted page streams and
font maps, nested tagged ancestry, links, loose-item labels, grid baselines and
numbered notes. Run them with `cargo test --test pdf_list_joint_pagination_test`.

Inline-object regressions in `tests/pdf_inline_object_pagination_test.rs` inspect
selected shapes through emitted formula paths, image drawing operations, tagged
bounds, links and complete source text. They cover mixed-height paragraphs,
nested containers and numbered notes, and compare object dimensions with the
ordinary measured layout. Run them with
`cargo test --test pdf_inline_object_pagination_test`.

Blockquote regressions retain ancestor bars, spacing, tagged content and forced
chapter boundaries. `src/pdf/joint_pagination_note_tests.rs` checks numbered-note
reservations against emitted page boundaries and compares streaming with
monolithic emission. These bounded cases do not establish universal visual
superiority or eliminate the fallback limits above.

## Uniform-grid core API

`franken_markdown::pagination::plan_pagination` plans a complete, uniform-line-grid
publication from `layout::ParagraphCandidates`. It jointly chooses a measured
line-breaking variant for every paragraph and page boundaries, including breaks
inside long paragraphs. It returns the chosen variants and every half-open line
fragment, not merely the paragraphs at which a page starts.

This additive line-grid API is separate from the mixed-height planner used by
PDF rendering and from the legacy `layout::solve_2d_optimal_pagination` heuristic.
A line-grid plan alone is not evidence of improved PDF output.

## Use the selected variants and fragments together

```rust
use franken_markdown::pagination::{
    plan_pagination, PaginationOptions, ParagraphPolicy,
};

// candidates: &[franken_markdown::layout::ParagraphCandidates]
// Each candidate owns the actual LineBreak values produced by the host's
// line-breaking phase. Count-only candidates may leave `lines` empty.
let policies = vec![ParagraphPolicy::default(); candidates.len()];
let plan = plan_pagination(
    candidates,
    &policies,
    PaginationOptions {
        page_capacity_lines: 48,
        max_pages: Some(12),
        ..PaginationOptions::default()
    },
)?;
for fragment in &plan.fragments {
    let chosen = &candidates[fragment.paragraph_index]
        .variants[fragment.variant_chosen];
    // With measured (not count-only) candidates:
    let lines = &chosen.lines[fragment.line_start..fragment.line_end];
    // Place these lines on fragment.page_index, starting at
    // fragment.page_line_start. Do not reflow a different variant afterward.
}
```

All coordinates are zero-based. `initial_used_lines` accounts for content already
on the first page without inventing a fragment for it. Input candidates are
borrowed and unchanged. Empty input yields no pages unless the first page is
already occupied. Empty variant sets, zero-line variants, and inconsistent
nonempty line arrays are rejected instead of silently losing paragraphs.

## Constraints and objective

By default, internal paragraph breaks must leave at least two lines before the
break (`orphans`) and at least two lines in the continuation fragment (`widows`).
A middle fragment is subject to both applicable minima. One-line paragraphs that
fit without an internal break remain legal. Minimum zero disables that minimum.
A `None` penalty makes a minimum hard; `Some(weight)` explicitly permits each
missing line at the supplied cost. The planner never silently relaxes a hard rule.

`ParagraphPolicy` can require a paragraph to stay together, bind its last fragment
to the following paragraph's first fragment, or force a page before it. A forced
break conflicting with a keep bond is infeasible. No empty pages are introduced,
including for a forced break at the start of an empty publication.

The exact signed objective is:

```
sum(chosen variant demerits)
+ page_cost * nonempty page count
+ unused_line_cost * sum(unused lines squared)
+ explicitly permitted widow/orphan deficits
```

The last page has no unused-line penalty unless `penalize_last_page` is enabled.
Costs use checked `i128` arithmetic; negative `i64` line-breaking demerits retain
their meaning. Equal scores prefer fewer pages, followed by stable traversal
order. No clock, floating-point cost, hash iteration, I/O, or new dependency is
involved.

`max_pages` is an optional **hard** positive bound, counting an occupied initial
page. It is not a cost that can be traded away. With this bound, the search retains
states separately by page count as well as occupancy. Otherwise, a cheap path
using more pages could incorrectly discard the only path that can finish within
the limit. Continuation states carry the same additional dimension.

For example, with capacity 5, paragraph A may have a 10-line variant costing 0 or
a 5-line variant costing 200; paragraph B has 5 lines. At page cost 100, the
unconstrained optimum uses the 10-line variant and three pages (cost 300).
With `max_pages: Some(2)`, the correct answer uses the 5-line variant and two pages
(cost 400). Occupancy-only state pruning cannot safely solve this constrained case.

## Search and failure contract

The search is an acyclic shortest-path dynamic program. At a paragraph boundary,
future choices depend on occupied lines, fixed paragraph policies, and used page
count when bounded. Inside one selected variant, continuation choices depend on
the next unplaced line and, when bounded, used page count. Dominance compares only
states with identical future constraints. Backpointers reconstruct a complete
ordered line partition without recursively copying candidate paths.

Explicit `PaginationLimits` bound paragraphs, variants, candidate lines, page
capacity, transitions, and retained backpointer nodes. Exhaustion, arithmetic
overflow or infeasibility returns a typed error, never a partial result advertised
as optimal. Raising a work budget can permit a larger exact search; it does not
change the objective or silently switch to a heuristic.

`src/pagination_tests.rs` contains coverage/cost/constraint audits and an
independent unpruned exhaustive oracle. Run the actual Rust tests with
`cargo test pagination` in the repository's configured toolchain. An independent
executable model was also compared against enumeration during implementation;
that model check is not a Rust compilation, WASM, PDF visual, or benchmark result.
