# Bidirectional text in native Flow

`ResumableFlowDisplay::to_bidirectional_display_list` adds a caller-shaped,
explicit-base paragraph path for the bounded Latin/basic Arabic profile in
`fmd-font::text_run::bidi::BidiParagraph`. It resolves directional context
before wrapping, then reorders each final line. Headings, ordinary prose,
inline styles and links, lists, quotes and table cells use this same path.

The ordinary `to_shaped_display_list` and `to_styled_display_list` APIs retain
their existing behavior. The new method does not select or download an Arabic
font, broaden the bundled browser font profile, or enable platform font lookup.
Applications supply an immutable font registry and a shaping callback.

## Shaping contract

The callback takes the existing text, font size, block role and inline style,
followed by `FlowShapingContext { direction, script }`. Its text is the original
logical UTF-8 substring. Both fields are resolved by the paragraph engine,
including numeric and punctuation fragments that cannot choose a direction
from their own text. A callback that ignores the requested direction or script
is refused before a display list is returned.

The callback can use the public bounded `Font::shape_budgeted` API, passing
the context's direction and script in `ShapeOptions`. Convert its result using
`OwnedTextRun::from_shaped_run` with the same context and the scale
`font_size / units_per_em`. Keep a single `ShapeBudget` across speculative
measurement, final reshaping and every physical line. The caller controls
language, font selection, font identities and fallback policy. Retain accurate
optional vertical metrics when the host can provide them.

Glyph mirroring changes the selected RTL punctuation glyph while preserving
the original text and UTF-8/UTF-16 clusters. The renderer never reverses the
source string to imitate bidi shaping. Arabic-Indic numbers retain LTR glyph
order and their Arabic shaping script.

## Wrapping, placement and interaction

Each physical input paragraph is resolved once. Number context and matching
brackets therefore survive a wrap. Only each chosen line's trailing spaces
are reset to the paragraph base direction before visual reordering.

Temporary measurement windows obey both byte and directional-run limits.
An unfinished last line is remeasured in the following window; a work boundary
cannot create a visible break. Every final fragment is shaped again at its
actual line boundary, and the sum of final advances must fit the available
width. Indivisible clusters, including supported ligatures and attached marks,
remain whole. An impossible fit returns an error.

Text items stay in logical order for source traversal and copying. Their
coordinates and retained glyph runs carry visual order. Each item keeps its
original enclosing Markdown source span, while its caret and selection byte
and UTF-16 ranges are local to the item's reading text. The unsplit semantic
reading node retains the full original paragraph. Link anchors and strike
marks use the same final coordinates as their owning fragments.

Explicit table alignment remains physical left, center or right. Unspecified
alignment follows the paragraph base direction. Table column measurement and
final cell layout use the same directed shaper and shared work allowance.

## Transactional editing

`dep_invalidation::BidirectionalFlowSession` combines this layout path with
the existing editor's source, asset and revision transactions. Construct it
with `new` or `new_with_source_options`, an explicit base direction and the
same five-argument shaping callback. `base_direction()` remains fixed for the
session. Read-only source, display, dependency, asset and revision queries are
available through the existing `FlowSession` interface.

`edit`, `edit_many`, `replace_source`, `reflow`, `provide_asset`,
`provide_assets`, `reload_assets` and `set_code_highlighting` all require a
directed callback and preserve the selected rendering mode. The wrapper does
not expose mutable access to an ordinary session, so a resize or asset
completion cannot accidentally replace a directional display with an
undirected one. Source options and optional syntax highlighting survive the
same operations. The immutable base direction can be changed by constructing
a new session from the desired source and resources.

Every fallible layout completes before the new source, display, options,
assets and revision are published. Stale revisions, invalid edits, bad asset
batches, missing glyphs, unsupported text and budget failures preserve the
previous snapshot. A caller's shaping callback still owns its own external
side effects and font/resource lifetime; the session cannot roll those back.
Asset reuse retains the existing explicit host authorization contract.

For non-session callers, `to_bidirectional_highlighted_display_list` applies
the same bounded syntax paint after directional layout. Highlighting does not
reshape or reorder glyphs. Enabling smart punctuation preserves the source
option through edits, but a generated character outside the admitted text
profile is still refused.

`tests/flow_bidi_session.rs` exercises actual parsing, shaping and display
publication through edits, batches, resizes, image completion/reload and
highlighting. It checks that failed operations preserve the complete prior
snapshot and that successful updates match a fresh directional layout.

`tests/production_arabic_consumers.rs` carries the unchanged Kufi and Naskh
faces through the actual Flow and editor paths. Nine independent HarfBuzz
cases per face check glyphs, advances, mark offsets and source clusters;
editor cases retain joined marks through edits and narrow wrapping and keep
the previous display intact after a refused source update. Naskh's contextual
zero-advance glyphs remain present in the retained output.

## Admission and current limits

The profile admits the same Latin/basic Arabic letters and attached marks,
ASCII and Arabic-Indic numbers, ASCII punctuation, Arabic comma/semicolon/question
mark and spaces as `BidiParagraph`.
It does not provide full Unicode bidi or script coverage. Explicit embeddings,
isolates, tabs, unknown scripts and unsupported shaping mechanisms remain
errors. Physical newlines are separate paragraphs in this API.

Font compatibility remains narrower than that character repertoire. The
original `FmdBidi.ttf` fixture exercises the paragraph adapter. The native
shaper now also qualifies the unchanged Noto Kufi Arabic Regular v2.102 and
Noto Naskh Arabic Regular v2.004 faces against 45 and 60 independent
default-feature HarfBuzz cases. These cover component-aware ligature marks,
GDEF mark filtering, multiple substitution and nested contextual actions.
The faces remain test fixtures; applications provide their bytes and shaping
callback. Noto Sans Arabic and DejaVu Sans still require additional contextual
substitution formats or contextual positioning. The callback must provide a
font and shaper that support its requested text. These checks do not qualify
arbitrary Arabic fonts, and unsupported mechanisms are never silently disabled.

Arabic joining across an intra-word style or link boundary is refused because
the callback currently receives one independently shaped fragment. A style
change between complete Arabic words is supported. Bidirectional composition
with inline images or formulas also remains an explicit error. Ordinary LTR
inline images and formulas keep their existing composition path.

`FlowLayoutError::Bidirectional` preserves the font engine's typed admission
error. `UnsupportedBidirectional` identifies an unsupported composition.
Existing total shaping-byte, per-call, item, line and source limits still apply;
every measurement retry is charged. Failure returns no partial display list.

## Executable evidence

`tests/flow_bidi.rs` drives the real public engine with the original
`FmdBidi.ttf` fixture. It checks all 78 saved independent FriBidi orders in
actual positioned Flow glyphs, wrapped lines against the independently saved
paragraph/line vectors, and five HarfBuzz glyph/advance/offset cases for
mirrored punctuation, marks and Arabic numbers. The same suite covers style
and link placement, caret/selection round trips, tables and nested ownership,
window-size invariance, explicit failure cases and unchanged ordinary Latin
geometry. These native tests do not establish generated WASM or browser UI
qualification.
