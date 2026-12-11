# SVG poster rendering

SVG is a standalone, single-page export. Renderer-generated text uses
outlined fonts and deterministic glyph definitions, without `<text>`,
`foreignObject`, JavaScript or a browser math dependency. Explicit PNG/JPEG/GIF/SVG
image resources retain their own content; see `SVG_RESOURCES.md`.

## Table of contents

`[TOC]`, `[[TOC]]` and `[[_TOC_]]` paragraphs render linked body outlines, with
optional marker depths such as `[TOC:2]`. Library/browser `toc` options and native
`--toc` insert an automatic outline before the first body heading when no body
marker owns placement. Rows use normal outlined text, wrapping and keyboard
accessible SVG links. See [SVG tables of contents](SVG_TOC.md) for native,
browser, worker and MCP usage, note handling and work limits.

## Mathematics

Inline math, display-style inline math, and math blocks use the existing
`fmd-math` TeX engine. The adapter preserves positioned glyph face identities,
script scales, fraction and overline rules, and drawn radical/delimiter paths.
All geometry is converted from y-up em coordinates to the SVG page's y-down
point coordinates. Glyph outlines use the existing deterministic definitions.

The layout box includes both advances and ink bounds, including italic
overshoot. Inline lines and table rows grow to accommodate formula ascent and
descent; display blocks are centered. A formula wider than its available
measure scales uniformly as an indivisible box instead of clipping or breaking
apart. This may make unusually large equations small: the poster is not a
multi-page equation-breaking engine.

Math fonts initialize only when a formula needs them. Plain prose does not
pay for the math face roster. The adapter adds no third-party dependency.

Unsupported mathematics stays visible as monospaced source. To distinguish a
fallback from successfully typeset math, use the additive diagnostic API:

```rust
use franken_markdown::{parse_markdown, svg::{SvgOptions, render_svg_with_diagnostics}};

let doc = parse_markdown("A formula: $x^2 + \\frac{1}{y}$.");
let (bytes, report, warnings) = render_svg_with_diagnostics(&doc, &SvgOptions::default());
for warning in warnings {
    eprintln!("{}: {}", warning.code, warning.message);
}
# let _ = (bytes, report);
```

Stable codes: `svg_math_unsupported` (shared-engine parsing/layout error),
`svg_math_fonts` (unavailable face), `svg_math_limit` (source or geometry count),
and `svg_math_geometry` (invalid numeric geometry). Limits are 64 KiB source,
65,536 primitives, 65,536 drawn-path segments, and finite coordinates of at
most one million em in magnitude. Engine-side parsing limits still apply.
Diagnostics are returned in paint order, once per failed occurrence, not during
table measurement. Existing `render_svg` and `render_svg_with_report` signatures
remain unchanged and discard these additional diagnostics.

`SvgReport.paths_emitted` counts unique **glyph definitions**, not standalone
radical/delimiter paths. `glyphs_drawn` counts emitted glyph uses, including math.

## Text flow

Recognized fenced-code languages use the shared syntax highlighter and effective
theme palette. Classification spans a complete fence, so multiline comments and
strings retain their context through tab expansion and wrapping. Colors are
applied to already-shaped glyph clusters; token boundaries never change the
code's fonts, spacing, line breaks or panel height. Unknown languages stay plain.
See [SVG code highlighting](SVG_CODE_HIGHLIGHTING.md) for usage and work limits.

Styling boundaries do not insert spaces or create word breaks. Source spaces
become explicit measured gaps; consecutive hard breaks retain blank lines.
Inline-code spacing and nonbreaking spaces are preserved. Overlong tokens use
the existing cluster-boundary emergency wrapper without dropping characters.
Combining clusters stay intact; contextual fragments are reshaped at their
actual line boundaries. Fenced code
wraps with measured advances, preserves spaces, and expands tabs to four-column
source stops. Its panel height includes every wrapped line. Raw HTML is drawn
as inert source text, never executed or silently discarded.

### Authored optional breaks

Prose supports a soft hyphen (`U+00AD`, including `&shy;`) and zero-width space
(`U+200B`, including `&#x200B;`) as optional line-break instructions. An unused
instruction draws no glyph and consumes no advance. Text on both sides shapes
together, retaining the same ligatures, kerning and combining-mark placement as
the visible word without the instruction. A selected soft-hyphen break paints
one measured hyphen in the instruction's own style and link; a selected
zero-width-space break adds no glyph. Heading, list, quotation, table-cell and
endnote prose use the same policy.

Leading, trailing and consecutive instructions do not create empty words,
extra spaces or blank lines. A consecutive mixture keeps the first soft hyphen
and its style. An instruction before a supported combining mark cannot split
that mark from its base. Inline/fenced code, raw-HTML source, TeX and image
payloads remain literal or opaque; the prose policy does not edit those sources.

The planner uses bounded fragment and penalty candidates, then reshapes the
actual selected physical fragments before accepting their geometry. Unchosen
instructions within a fragment remain absent from font lookup. If isolated
fragment estimates propose more lines than a fitting joined-word plan, the
joined plan wins. Invalid or infeasible candidates fall back to measured
authored opportunities and the existing cluster-safe emergency wrapper; an
optional hyphen is never stranded on a line by itself. This does not claim
global optimality over all possible contextual-shaping alternatives.

At most 2,048 internal instructions are retained per source word, and the
optional paragraph graph admits at most 2,048 word/fragment candidates. Greedy
repair separately limits examined source/run work to 1 Mi units. Exhausted
instruction retention or repair reports `svg_discretionary_limit` and preserves
all remaining visible text through the ordinary emergency path. The paragraph's
existing source-byte, run, glyph and output limits remain in force. No new
setting or feature flag is needed, and words without these instructions retain
their previous layout and output.

### Whole-paragraph line breaking

All SVG entry points now use the shared Knuth–Plass breaker for bounded ragged
paragraphs, including headings, table cells and nested block content. Equal-style
pieces first coalesce and are shaped once. Each source word becomes one measured
box containing its complete styled, math and image runs. Real source spaces
become breakable glue; authored optional breaks use the separate penalty and
geometry-validation policy above. No font scaling, interword stretch, shrink
or new dictionary hyphenation is introduced by the planner.

The objective is the sum of `(badness + 1)^2` over chosen lines. For non-final
lines, badness is the shared fixed-point cubic of natural shortfall divided by
the available width; a fitting final line has zero badness. Thus the planner can
move a word off a crowded earlier line to avoid a short middle line. This is an
optimization of that stated objective, not a claim of universal aesthetic
superiority. The final line remains ragged, not stretched to the right edge.

Decision boxes and gaps round outward to milli-points and the available width
rounds inward. Painting retains the original prepared geometry. Before consuming
any runs, the adapter verifies a complete ordered partition and checks the actual
unrounded width of every planned line. A rejected plan never drops source or
partially installs a new layout. Explicit hard breaks delimit independent
paragraphs and preserve consecutive blank lines and a final empty line.

An overwide source word without usable authored opportunities, including
attached mixed styles, returns the paragraph to the existing cluster-safe
greedy wrapper. Fenced code retains its existing
whitespace-preserving wrapper. The optimizer admits at most 2,048 words, 8,192
runs and 256 KiB of prepared text per hard-break-delimited paragraph. Crossing
one of these limits streams the complete paragraph through the old wrapper and
emits `svg_paragraph_limit` once when painted, preserving other resource/shaping
warnings. These are planner work/retention limits, not a whole-render heap quota.
No output or glyph-size budget is weakened.

Normal SVG exports need no new option or feature flag. Paragraph line boundaries,
block heights and following content positions can intentionally differ from the
previous greedy output, while prepared glyph metrics and source content remain
unchanged. Supplied fonts, inline mathematics, image layout and endnotes continue
through their existing render paths. HTML and PDF algorithms are unchanged.

## Endnotes

All SVG entry points prepare complete numbered endnotes using the same AST
pass as PDF. References become `[n]`, and a Notes section follows the document.
Code, lists, quotes, tables, equations, images, headings and inline formatting
inside notes keep their structure instead of being flattened or omitted.

Numbering follows first use in the main body, then references found in those
notes. Cycles do not expand recursively: each definition is emitted once.
Unreferenced definitions follow in source order; duplicate identifiers use the
first definition. Undefined references remain visible as `[^id]`. These are
endnotes, not page-bottom footnotes or clickable superscripts.

`Document::with_endnotes()` exposes the shared preparation for other hosts.
It never mutates the source. Ordinary documents and already-prepared documents
are borrowed, so explicit preparation followed by SVG/PDF rendering neither
clones a note-free AST nor creates a second Notes section. Resources and
recoverable warnings inside notes use the ordinary SVG rendering path.

## Typography and page geometry

The shared theme is resolved before layout. Its integral `spacing.base_px` maps
16 CSS pixels to the existing 11-point body baseline; the shared `TypeScale`
resolves the complete heading/body/code/table ladder with a 6..24-point body
range. All named font-scale presets therefore affect actual glyph sizes, line
breaks and poster height. Custom factors inherit the theme's whole-pixel root
rounding; this is not a final transform of a fixed-size rendering.

`max_width_pt` remains a physical poster width in points. All four page margins
come from `theme.page.margins`. Asymmetric margins are retained when they fit;
if necessary, left/right margins are reduced proportionally to preserve 72
points of content width. Negative, non-finite or over-limit numeric values
receive deterministic defaults and `svg_layout_adjusted` warnings. Supported
width is 144..14400 points, individual margins are 0..14400 points, body leading
is 1..4, and table padding is 0..8 em. A zero-margin empty poster still has a
positive one-point height.

Table padding is measured in ems of the effective table size. This intentionally
changes the historical fixed 6/4-point padding: default theme values now control
table density. Code panel padding and quote/definition spacing scale with the
body. Nested containers stop consuming indentation when one body em remains.

Wide tables continue in successive column panels down the poster. Each panel
retains its source headers and rows; the first source column repeats as row
context when at least two readable columns fit. A very narrow nested table uses
single-column panels in source order. Column allocation accounts for table type
size and padding, preserves a readable minimum before distributing extra width,
and reduces padding when only one text em remains. Text size stays unchanged.
Tables that already fit retain their ordinary placement. Links, inline styling,
mathematics and embedded images remain attached to their source cells; decimal
alignment and financial footing rules follow the corresponding source columns
across panels.

Merged cells retain their combined width and height. Ordinary row heights are
established from final-width rich-cell wrapping before vertical span demands
are distributed over their participating rows. Each logical owner paints its
content once; interior horizontal and vertical borders are omitted, and a
vertically merged header keeps its fill over the complete cell. Only heights
survive the measurement pass, so the poster does not retain a second complete
shaped table.

A cell keeps its complete geometry when its source-column range fits in a
panel. A header that crosses a panel boundary repeats its label, styles and
links over the columns it covers in each panel, retaining its vertical extent.
A cut body span uses rectangular column slots and keeps a single-column
vertical owner where its original source cell remains visible. Complete spans
elsewhere in the same panel stay merged. SVG reports `svg_table_span_fallback`
once per affected authored table.

List items share a gutter measured from their actual font and largest marker;
when a usable hanging layout cannot fit, the complete marker wraps above the
item rather than overlapping it. Empty items still receive a line. Ordered
list ordinals continue past a host-supplied `u64::MAX` start without overflow.

Mathematics scales with text; image dimensions retain their intrinsic point
size, subject to fitting the available measure. Explicit theme appearance uses
its selected palette. Auto is deterministic light, with no system appearance
lookup or media-query behavior. The CSS readable-measure/radius tokens, PDF
paper height, and code-ligature policy are not implemented by this poster path.

Default-size prose retains its historical metrics. Tables, invalid geometry,
wide list markers and explicitly scaled or appearance-configured documents have
intentional output changes. Existing SVG option/report structures are unchanged.

## Remaining scope

The poster does not add dictionary hyphenation, justified text, pagination or
full complex-script shaping. Overwide-word and over-budget paragraphs retain
greedy emergency layout. Emergency token wrapping is not a full Unicode
grapheme/line-break implementation. Unresolved images
retain alt-text placeholders. The poster is single-page with deterministic
explicit appearance selection.
SVG changes do not change the HTML or PDF rendering algorithms.

## Verification

`src/svg/text_tests.rs` and `src/svg/math_tests.rs` exercise the actual painter,
including direct comparisons to the shared TeX engine's glyph/rule geometry,
vertical clearance, width fitting, fallback diagnostics, and determinism. They
run both in library tests and the existing `tests/svg_test.rs` standalone path.
`tests/svg_endnotes_test.rs` checks complete SVG output against explicitly
prepared documents, resource-bearing notes, cycles and PDF preparation parity.
`src/svg/geometry_tests.rs` checks real painter placement and sizing, and
`tests/mcp_svg_geometry_test.rs` compares configured file responses and saved
artifacts against the native core.

`src/svg/code_tests.rs` checks complete-fence classifications, UTF-8 and tab
projection, positioned clusters, custom fonts and bounded fallback.
`tests/svg_code_highlighting_test.rs` checks actual emitted token colors, exact
geometry parity with plain code, nested/note fences, appearance, API parity and
diagram priority. Color parity masks only glyph fill values; every other emitted
byte remains part of the comparison.

`src/svg/paragraph_plan_tests.rs` compares the production shared-breaker adapter
with an independent exhaustive partition oracle and covers numeric admission,
rounding, source-word atomicity and fallback. `src/svg/paragraph_tests.rs` exercises
actual prepared fonts, glyph painting, math, resource warnings, hard breaks,
long-token fallback, budget reset and complete SVG output. Run these with
`cargo test paragraph` and the existing SVG integration suites.

`src/svg/discretionary_tests.rs` checks selected and unused authored breaks with
real fonts, including a known ligature/kerning fixture at exact fitting widths,
combining marks, instruction styling/link identity, literal code, opaque
resources, bounded fallback and complete emitted-SVG equivalence for unused
instructions. Run it with `cargo test --lib svg::text::discretionary_tests`.

The paragraph implementation checked an independent executable scoring model
against exhaustive enumeration on 5,000 cases. That model is not a Rust build,
font-shaping test, rendered visual comparison or performance measurement. The 17
new Rust tests were added but could not be executed on the authoring host.

The implementation session checked source hashes and `git diff --check` but
had no Rust toolchain or DSR runner. Compilation, tests, Clippy, rustfmt and
visual raster acceptance must be run in the normal DSR environment; this file
does not represent those gates as passed.
