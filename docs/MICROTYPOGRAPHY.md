# Microtypography cost hooks (bead qw1.7.5)

`franken_markdown` ships **fixed-point microtypography cost hooks** in
`src/layout.rs`. They are computational primitives — the deltas a renderer can
opt into — and are **off by default** (`MicrotypeOptions::DISABLED`), so default
HTML and PDF output is unchanged.

## Hooks

| Hook | What it computes |
|---|---|
| `MicrotypeOptions { protrusion, max_expansion_per_mille }` | Policy; `DISABLED` (default) and `CONSERVATIVE` presets |
| `protrusion_for_text(text, size, opts) -> Protrusion` | Legacy font-independent estimate of a run's boundary protrusion, scaled by the em |
| `right_protrusion_for_advance(ch, advance, opts) -> LayoutUnit` | Right-edge credit measured as a fraction of the actual boundary glyph advance |
| `protruded_fit_width(natural, text, size, opts) -> LayoutUnit` | The width to fit against once boundary punctuation is allowed to hang into the margin |
| `expansion_budget(line_width, opts) -> LayoutUnit` | Per-line font expansion/contraction budget |

The optical-margin table (right-edge per-mille): `. ,` = 550, `: ;` = 420,
`! ?` = 250, quotes = 350, brackets = 120, hyphens = 80. Production PDF
right-edge credit applies these fractions to the final punctuation glyph's
advance in its actual styled or fallback face, not to the font's full em.
A 3 pt comma therefore receives 1.65 pt of credit, rather than 6.05 pt in an
11 pt font. Zero/negative advances and inline objects receive no credit.

Quote backgrounds end at the physical right margin. Protrusion is disabled
inside quotations, including nested quoted paragraphs and lists; optional
glyph expansion still applies where supported. This policy is enforced before
line breaking and retained by the painter. Quoted paragraphs cannot reuse an
unboxed paragraph's cached protrusion layout. Tables and other ragged flows
continue to receive no protrusion credit.

## Determinism

Every hook uses **integer / fixed-point math only** — per-mille tables times
`milli_points`, accumulated in `i128`/`u128` and clamped to `i32`. No floating
point enters a layout comparison, so decisions are byte-stable across runs and
platforms (`tests/layout_test.rs::microtype_protrusion_and_expansion_are_integer_deterministic`,
`microtype_protrusion_table_is_stable`).

## Fixed-point contract and output regression coverage

The original em-scaled helpers remain available for callers without font
metrics, and their arithmetic tests remain unchanged. They no longer supply
production PDF right-margin credit. The measured helper's tests cover exact
fractions, rounding, disabled behavior, nonpositive widths and large advances.

`tests/pdf_quote_geometry_test.rs` adds the reported financial-prose quotation
and unboxed punctuation paragraphs for both bundled families, with and without
glyph expansion. It independently decodes emitted CIDs, font widths, text
positions and scaling to check containment and the punctuation's own advance.

## Status: wired behind `--microtype protrusion` (opt-in since 0.4.2)

The hooks are complete, tested, and now wired end-to-end for optical-margin
protrusion in justified PDF body paragraphs: `TextBox.protrusion` is
precomputed at box construction (font size and styled face known there), the Knuth-Plass
breaker fits against protrusion-adjusted line widths (O(1) edge lookups in
`MetricPrefixes`), the whole-paragraph fast path honors the same credit, and
the emitter shifts line starts left by the credited protrusion. Default renders
are byte-identical (tests/microtype_test.rs pins all four behaviors).
Expansion (font stretch) shipped as the `Tz` emitter (Unreleased): the justifier
already credits word boxes ±15‰ glyph elasticity (`glue_adjustments_into`), and
`build_segs_adjusted` now converts that credit into a uniform per-line `Tz`
operator (exact because the credit distribution is proportional to box width)
instead of flat letter-spacing. `--microtype expansion` enables glyph scaling
alone; `--microtype protrusion` enables both effects, and so do `full` and
`all`, which name the combination explicitly. `--microtype protrusion-only`
hangs punctuation without scaling glyphs. `--microtype-expansion PERMILLE`
(0..=50; unset, the expanding modes use 15) sets the expansion budget for any
mode; `0` turns expansion off and a positive budget turns it on, even with
`off`. Every front end (CLI, config, WASM tokens, MCP
`microtype`/`microtypeExpansion`, books) accepts the mode names in
`MicrotypeOptions::MODE_NAMES` (the CLI's enum is pinned to that list by a
test), and each takes the budget: `--microtype-expansion`, config
`microtype_expansion`, MCP `microtypeExpansion` and the WASM token
`microtype-expansion=N`. Related quality lever:
`--typography-homogeneous` (Verna DocEng '25 gradual adjacent demerits) refines
the KP fitness-class penalty for smoother inter-word spacing.

Both effects stay **off by default**, per the
`tests/artifacts/perf/qw1.7-reprofile/DECISION.md` gate (microtypography is a
*quality* feature that *adds* cost; line breaking is rank 4 / 7.5 ms and not
first-order). Turning them on by default is a separate quality decision that
needs golden-fixture review, not more wiring.

## Adjacent techniques (Unreleased)

- **River-seed demerits** (`--typography-antiriver`, opt-in): the KP inner
  loop penalizes a candidate whose previous line's last drawn inter-word
  space aligns (within 1% of the measure, natural-width prefix sums) with a
  space in the candidate line — the two-line seed of a whitespace river.
  Flat cost `1_000` per seeded edge; applies to ragged flows too.
  `tests/river_penalty_test.rs` pins: off = classic byte-identical, on never
  increases detected seeds across a fixed corpus, on is live.
- **Plass optimal pagination** (`--pdf-optimal-pagination`, opt-in): a
  document-wide DP over page partitions minimizing the total of the same
  void-badness + keep-penalty cost the greedy breaker applies per page
  (Plass & Li, 1981). Forced boundaries stay hard constraints; the final
  page stays unpenalized; break penalties are precomputed per index so each
  edge is O(1). `plass_pagination_tests` (in src/pdf.rs) pin legality,
  total-cost dominance over greedy, and a crafted myopia fixture where the
  DP strictly wins by trading void on one page for a kept-together block on
  the next.
- **SMAWK-accelerated line breaking — evaluated, deliberately NOT
  implemented.** SMAWK's O(n) total-fit DP requires the edge-cost matrix to
  be totally monotone (equivalently, the cost satisfies the concave
  quadrangle inequality). Three of our cost terms violate that premise by
  construction: (1) the flagged-hyphenation interaction
  `10_000·flag(i)·flag(j)` has non-monotone 0/1 flags (hyphen points
  alternate), so cross-differences take both signs; (2) overfull lines pay a
  deliberately *graded finite* `1e9 + overflow-scaled` cost so overflowing
  tokens self-isolate — a non-monotone ∞-substitute that breaks the
  feasibility-window nesting SMAWK relies on; (3) fitness-class adjacency
  makes the true objective chain-dependent (cost of edge (i,j) depends on
  the fitness of the line ending at i), and the class-stratified parallel-DP
  reformulation still inherits (1) and (2). Implementing SMAWK would either
  change break decisions (violating byte-determinism) or rest on an invalid
  monotonicity proof. The line DP is also not on the critical path (rank 4 /
  7.5 ms per the perf gate), so the speedup would buy nothing user-visible.

## Ragged-right body text (Unreleased)

`--pdf-ragged-right` (config `pdf_ragged_right`, MCP `raggedRight`, WASM
token `ragged-right`, `fmd book --pdf-ragged-right`) sets body paragraphs flush
left. The same Knuth-Plass search chooses every break, with each ragged line
scored by its shortfall over a **4 em rag zone**
(`ParagraphLayoutScratch::set_ragged_stretch`): badness is
`100 * (shortfall / zone)^3`, capped at 9733 so a line forced short by a long
next word stays legal. A dictionary hyphen (2500 demerits) therefore wins only
when the unhyphenated line would fall about 3 em short. Measured on a
1,900-line transcript at 12 pt on a 258 pt measure:

| Rag zone | Soft-hyphenated lines | Consecutive hyphens | Pages |
|---|---|---|---|
| none (measure-relative, as headings and table cells use) | 0% | 0 | 88 |
| 2 em | 12.6% | 24 | 85 |
| 3 em | 8.0% | 6 | 85 |
| **4 em (shipped)** | **3.5%** | **0** | **85** |
| 6 em | 0.5% | 0 | 87 |
| justified, for comparison | 10.1% | 6 | 82 |

Protrusion, expansion and gradual demerits act only on justified lines, so
`--microtype` and `--typography-homogeneous` do nothing in ragged text; river
demerits still apply. Headings, table cells and code keep their own ragged
scoring and are not dictionary-hyphenated.

## Multi-objective breaking + constrained tables (Unreleased)

- **Pareto line breaking** (`--typography-pareto`, opt-in): the KP search
  keeps bounded per-candidate fronts of non-dominated states over two demerit
  dimensions — structure (badness², fitness-class + gradual spacing, rivers,
  overflow) and hyphenation (break penalties, flagged-flag adjacency) —
  instead of one scalar winner. The final pick stays min-scalar, so the
  scalar total can never exceed the classic path's; the sweep in
  `tests/pareto_test.rs` (280+ hyphenation-bearing fixtures) confirms
  dominance everywhere and measures where the fronts actually change the
  chosen breaks. Measured result on this cost model: the classic scalar DP is
  already optimal on most real fixtures — pareto is a strict safety net for
  class-mismatch cases, not a change agent.
- **Constrained table layout (Marx & Stuckey, practical core)**: the column
  allocator (`allocate_table_column_widths`) is a min-plus DP over the
  discretized extra-width grid minimizing total height-sensitive wrap badness
  subject to the hard constraints (sum == budget, per-column minimum floor).
  `table_alloc_optimality_tests` (in src/pdf.rs) prove the DP's output
  matches EXHAUSTIVE enumeration of every legal grid allocation (with the
  identical sub-unit finish pass) on synthetic multi-column fixtures — the
  optimality certificate for the shipped algorithm. Full M&S profile
  automata for max-based row heights remain future work; the shipped
  surrogate (sum of per-column extra-line² penalties) is the standard
  practical stand-in.
