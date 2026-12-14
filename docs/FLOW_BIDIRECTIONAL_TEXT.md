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

## Admission and current limits

The profile admits the same Latin/basic Arabic letters and attached marks,
ASCII and Arabic-Indic numbers, ASCII punctuation and spaces as `BidiParagraph`.
It does not provide full Unicode bidi or script coverage. Explicit embeddings,
isolates, tabs, unknown scripts and unsupported shaping mechanisms remain
errors. Physical newlines are separate paragraphs in this API.

Font compatibility remains narrower than that character repertoire. The
original `FmdBidi.ttf` fixture exercises the supported lookup mechanisms;
installed Noto Sans Arabic, Noto Naskh Arabic, Noto Kufi Arabic and DejaVu Sans
still return typed `UnsupportedLookup` errors for ordinary Arabic text. Their
selected tables need additional contextual or multiple substitutions,
mark-to-ligature positioning, lookup flags or mark filtering. The callback must
provide a font and shaper that support its requested text. These tests do not
qualify arbitrary production Arabic fonts, and unsupported mechanisms are
never silently disabled.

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
