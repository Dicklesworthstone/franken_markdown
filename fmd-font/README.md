# fmd-font

Dependency-free, safe Rust font mechanics for native and WASM consumers.
Markdown, score engraving, lyric alignment, and document layout stay outside
this crate.

## Strict font subsets

The additive `Font::try_subset`, `try_subset_glyphs`, and
`try_subset_glyphs_with_lookup` APIs return `Result<Subset, SubsetError>`.
`Subset` contains bytes, a dense original-to-subset glyph map, and an explicit
`EmbeddingFormat`. Glyph zero is retained; absent glyphs map to
`MISSING_GLYPH_REMAP`. Input order and duplicates do not change output bytes.

```rust
use fmd_font::{Font, EmbeddingFormat};
# fn example(bytes: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
let font = Font::parse(bytes)?;
let subset = font.try_subset_glyphs(&[font.glyph_index('A')], &['A'])?;
match subset.format {
    EmbeddingFormat::TrueType => { /* sfnt glyf: PDF FontFile2 */ }
    EmbeddingFormat::OpenTypeCff => {
        // OTTO, name-keyed CFF1: FontFile3 with /Subtype /OpenType.
        // Select a compatible simple-font encoding/dictionary. These are not
        // CID-keyed CFF bytes, and must not be labeled FontFile2.
    }
}
# Ok(()) }
```

Errors distinguish unsupported formats/operators, missing tables, invalid
requested glyph IDs, malformed data, resource budgets, and output capacity.
They carry a table tag and, when available, a glyph or local byte offset.
No error contains a host path. Reads propagate their failure where it occurs.

Existing Option-returning APIs retain their TrueType-only behavior and legacy
malformed-composite tolerance. Successful TrueType subset bytes and maps are
unchanged. Use the strict APIs when malformed input must be refused.

Large BMP-only subsets retain their complete mappings: when the historical
format-4 representation no longer fits, the writer compacts adjacent mappings
and can use a Unicode format-12 map. Small-subset bytes stay unchanged.

The optional `cjk-face` feature exposes `bundled::noto_sans_cjk_sc()`, a static
Regular-weight Noto Sans SC subset for 28,215 mapped Han/kana/punctuation
characters. It implies `bundled-faces`; it adds no runtime dependencies. See
[the artifact's repertoire and provenance](fonts/noto-sans-cjk/README.md).

## CFF1 outlines

`Font::cff_outline(gid)` returns move, line, cubic-curve, and close commands,
plus horizontal metrics. It does not approximate cubic curves with quadratics.
The subsetter decodes selected outlines and emits deterministic, unhinted,
subroutine-free CFF1 with ascending glyph renumbering and rebuilt sfnt tables.
Sparse subsets preserve metrics and geometry; unused glyph programs disappear.
The caller must supply every pre-shaped glyph that it needs.

Supported Type 2 mechanics include standard drawing operators, flex operators,
stem/hint masks, deterministic arithmetic and conditionals, stack manipulation,
glyph-local transient storage, and bounded local/global subroutines. Computation
preserves pending widths and drawing operands, including across subroutine calls.
See [Type 2 operator support and bounds](../docs/CFF_TYPE2_OPERATORS.md).
Name-keyed and CID-keyed
CFF1 with the standard design-unit top FontMatrix are supported. CID fonts
use FDSelect format 0 or 3 to select each glyph's font dictionary and private
subroutines. Calls from global subroutines retain that same local dictionary.
The sfnt Unicode `cmap` addresses glyph IDs independently of the source CIDs;
normalized subsets remain name-keyed OpenType CFF with fresh ascending glyph
IDs, retaining the existing embedding format.

CFF2, per-font-dictionary matrices, nonstandard top matrices, seac, and
the nondeterministic random operator return typed refusals. CID font dictionaries,
selectors, and charsets are validated before any glyph is decoded, including
structures for glyphs outside the requested subset. Charsets support formats
0, 1 and 2 and must contain unique, in-range CIDs. Selectors must cover every
glyph with valid font-dictionary indices; range selectors require ordered
ranges beginning at glyph zero and an exact glyph-count sentinel.

Validated CFF directories are initialized once per font and shared by parsed
clones. CharStrings and subroutine INDEXes retain compact offsets into the
immutable font bytes: decoding a glyph does not allocate or walk the entire
font's glyph array again. Cache initialization and use are thread-safe and
do not depend on host files, font discovery, or a platform shaping engine.
Directory parsing has a shared work limit that also bounds aliased structures.
Charstrings have bounded stacks, recursion, instructions, and output commands;
subsetting also bounds total decoded commands. Font license obligations still
apply to embedding and redistribution.

[`fonts/test-cid-cff`](fonts/test-cid-cff/README.md) contains tiny original
fixtures and independently decoded FontTools references for both selector
formats, multiple private dictionaries, nested global/local subroutines,
nonidentity CIDs, cubic bounds, and sparse Unicode subsets. Font collections
(`.ttc`/`.otc`) use the explicit extraction API below; `Font::parse` continues
to accept standalone faces only.

## Font collections

`collection_face_count(bytes)` validates a TTC/OTC header and its face-directory
pointers and returns the number of faces. `extract_collection_face(bytes,
face_index)` selects a zero-based face and returns standalone sfnt bytes for
the existing font and renderer APIs:

```rust
use fmd_font::{Font, collection_face_count, extract_collection_face};
# fn example(collection: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
let count = collection_face_count(collection)?;
if count > 0 {
    let selected = extract_collection_face(collection, 0)?;
    let font = Font::parse(selected)?;
    let subset = font.try_subset(&['A', '日'])?;
}
# Ok(()) }
```

TTC header versions 1.0 and 2.0 are supported, including mixed TrueType/CFF
collections and tables shared by different faces. Extraction preserves table
bytes, sorts the selected sfnt directory, rebases offsets, and regenerates
table checksums and `head.checksumAdjustment`. Digital signatures from either
the collection header or a selected `DSIG` table are omitted because the
container rewrite invalidates them. Signature metadata is bounds-checked;
this API does not authenticate source signatures.

The source collection and extracted face are each limited to 32 MiB, with at
most 1,024 faces and 4,095 tables per face. Checked output-size accumulation
prevents shared source tables from amplifying into an oversized standalone
font. Duplicate table tags, invalid ranges, and missing or truncated `head`
tables are rejected before output allocation. `CollectionErrorKind` separates
invalid face indices from malformed input, unsupported containers, and limits;
errors carry bounded face/table/offset context without host paths.

Extraction is a container operation. It preserves optional layout and variable
font tables; `Font::parse`, instancing and renderer validation still determine
which font programs are supported. It does not add CFF2 decoding, discover
installed fonts, choose a face implicitly, or modify the supplied collection.
The original mixed-format fixtures and independent FontTools checks are
documented in [`fonts/test-collection`](fonts/test-collection/README.md).

## Explicit shaping runs

`Font::shape(text, &ShapeOptions)` accepts an explicitly supplied font, script,
OpenType language tag, direction, and feature switches. It returns glyph IDs,
advances and offsets in font design units, and UTF-8 source-cluster ranges.
`ShapedRun::logical_text()` retains the exact original text. Ligatures span
contributing input; attached marks share their base cluster. Glyphs are returned
in visual order with positive horizontal advances.

```rust
use fmd_font::shaping::{Direction, ShapeOptions};
# fn example(font: &fmd_font::Font) -> Result<(), fmd_font::shaping::ShapeError> {
let options = ShapeOptions {
    script: *b"arab",
    language: *b"dflt",
    direction: Direction::RightToLeft,
    features: &[],
};
let run = font.shape("بَب", &options)?;
assert_eq!(run.logical_text(), "بَب");
# Ok(()) }
```

Coverage is deliberately bounded:

- `latn` LTR: U+0020–U+024F and U+0300–U+036F combining marks.
- `arab` RTL: basic letters U+0620–U+064A, U+064B–U+065F and U+0670
  marks, Arabic-Indic digits, ASCII punctuation, and the Arabic comma,
  semicolon and question mark (U+060C/U+061B/U+061F). Unicode 17 joining types
  choose isolated/initial/medial/final forms; required ligatures then apply.
- `arab` LTR: Arabic-Indic U+0660–U+0669 digits, ASCII digits and common
  ASCII punctuation and U+060C. This numerical profile preserves numeral order and
  applies the font's Arabic layout tables; Arabic letters and marks remain
  restricted to RTL runs.
- RTL ASCII `()[]{}<>` select their mirrored counterpart glyphs. Logical text
  and source-cluster ranges retain the original characters and offsets.
- GSUB single, multiple and ligature substitutions, and chained contextual
  substitution format 3, including extension wrappers. Context records address
  the live input sequence after earlier substitutions expand or contract it;
  nested lookups apply their own filtering flags.
- GPOS single positioning, pair positioning (glyph and class formats),
  mark-to-base, mark-to-ligature, and mark-to-mark, with format-1 anchors.
- GDEF glyph classes, mark attachment classes and mark filtering sets drive
  lookup filtering. Marks retain their logical ligature component through
  substitution, including marks skipped by a ligature lookup.
- Arabic marks use bounded Unicode 17 combining-class and UAX #53 ordering
  before substitution. Only the transient glyph sequence is reordered; the
  original text and source ranges remain intact.
- Feature order: `ccmp`, `locl`, Arabic forms, `rlig`, `liga`, then `kern`,
  `mark`, `mkmk`. Explicit unknown features, required disabled features, and
  selected unsupported lookup mechanisms are errors.

**For `Font::shape`, the caller performs bidi segmentation, normalization and font selection.**
This API does not claim universal Arabic/font coverage. Other contextual
substitution formats, cursive attachment, variable/device positioning, ZWJ/ZWNJ,
other scripts, and other directional combinations are outside this version's
contract. Missing glyphs, unpositioned marks, unsupported mechanisms, and
malformed fonts are distinct errors. Marks are never silently discarded.
There is no implicit host-font fallback. Limits are 4,096 input scalars, 64
consecutive marks, 4,096 output glyphs, 16 nested lookup levels, bounded layout
reads, and checked positioning arithmetic. Expanding substitutions retain their
original source range and cannot silently delete a character.

The unchanged Noto Kufi Arabic Regular v2.102 and Noto Naskh Arabic Regular
v2.004 production faces are qualified by 45 and 60 saved default-feature
HarfBuzz cases respectively. They cover joining, lam–alef forms, component
marks, stacked vowels, Arabic punctuation and numerals. Naskh also exercises
multiple substitution, nested contextual actions and base/mark recomposition.
Its zero-advance lam–alef parts retain their original source ranges and real
outlines. Tests exercise source interaction and actual outline rasterization.
The full OFL-licensed faces are test fixtures, not new bundled runtime
fallbacks; callers still supply their own font bytes. This qualification does
not cover arbitrary Arabic fonts or general Unicode normalization.

## Mixed-direction lines and device masks

Use `text_run::bidi::BidiLine::shape` for a single horizontal line of Latin and
basic Arabic. Pass the paragraph base direction explicitly. The line resolves
marks, spaces, ASCII and Arabic-Indic digits, ASCII punctuation and
U+060C/U+061B/U+061F, then shapes
runs in visual order. Parentheses, square brackets and braces use Unicode 17
BD16/N0 pairing, including nested, unmatched and mismatched brackets. The
comparison signs `<` and `>` mirror at odd levels but do not form bracket pairs.
`directional_spans` exposes the maximal directional ranges without a font;
shaping can further split an even-level range between Latin and Arabic numbers.
Logical UTF-8 and UTF-16 positions, caret affinity, visual movement and
selection rectangles remain available across directional boundaries.

For wrapping, resolve a `BidiParagraph` **before choosing line breaks**. Its
`logical_spans` preserve whole-paragraph context; `visual_spans(range)` applies
the trailing-space reset and reorders only the selected line.
`shaping_spans(range)` also supplies each span's OpenType script to a host
shaper. A fresh resolver on every wrapped substring would lose earlier Arabic
context for European numbers and bracket pairs that cross line boundaries.
`shape_line` supplies the single-face path, retaining paragraph-relative UTF-8
and UTF-16 ranges in its runs and interaction queries. Glyph origins stay local
to the physical line. The caller chooses breaks between shaping clusters.

Paragraph admission permits 65,536 scalars and 4,096 directional runs; each
selected line retains the existing 4,096-scalar/256-run ceilings. Separators,
explicit controls and unsupported scripts are refused. `with_auto_direction`
selects the first admitted strong character's direction, defaulting to LTR.
Keep a caller-owned `shaping::ShapeBudget` across `shape_line_budgeted` or
`Font::shape_budgeted` calls when composing styled lines or retrying fits. Its
limits can be tightened, and neither failures nor new fragments replenish it.
The profile rejects explicit bidi controls, non-ASCII brackets, unsupported
scripts and oversized inputs. Marks still require a preceding supported letter.
The caller still owns wrapping and font selection. The 63-entry bracket stack
follows Unicode 17's rule to discard all pairings on overflow; ordinary neutral
resolution then applies. The 256-run ceiling also includes script subdivisions.

Both `OwnedTextRun` and `BidiLine` expose `visit_outlines` and `rasterize`.
The resolver must return the actual face for each glyph ID. The engine
preserves the shaped advance, even for a zero-advance combining mark.

```rust
use fmd_font::{Direction, Font, FontId, FontOrigin};
use fmd_font::text_run::bidi::BidiLine;
use fmd_font::raster::{Grayscale, RasterOptions};
# fn example() -> Result<(), Box<dyn std::error::Error>> {
let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/test-shaping/FmdShaping.ttf"));
let id = FontId::from_font_data(bytes);
let face = Font::parse_static(bytes)?;
let line = BidiLine::shape(&face, "aبَبb", Direction::LeftToRight, id,
    FontOrigin::BundledFace, 12.0)?;
let mut rasterizer = Grayscale::default();
let options = RasterOptions { origin: [8.25, 24.0], scale: 1.5, ..Default::default() };
let masks = line.rasterize(options, |key| (key == id).then_some(&face), &mut rasterizer)?;
assert_eq!(masks.len(), 5);
# Ok(()) }
```

Coordinates are absolute device pixels, with positive y down. Place the
row-major 8-bit coverage at each mask's integer `bounds.left` and `bounds.top`.
Bounds enclose the control points and can contain transparent padding.
`Grayscale` uses nonzero winding and unhinted quadratic and cubic geometry.
`SnapVerticalMetrics` rounds the shared baseline and vertical metrics only.
TrueType bytecode requests return `UnsupportedHinting`. Supply your own
`MaskRasterizer` to use a different scan converter.

Budgets span the whole line, including every directional run. Limits include
4,096 glyphs, 262,144 path commands, a 2,048-pixel dimension, 16 MiB of
mask storage and separate decode and scan-conversion allowances. Run
`cargo test -p fmd-font --test bidi_line --test bidi_punctuation --test raster_test`
to check mixed-direction interaction, bracket/numeral output and the FreeType
coverage references. [`fonts/test-bidi`](fonts/test-bidi/README.md) records the
independent FriBidi and HarfBuzz expectations, including the documented
bracket-depth difference between FriBidi 1.0.16 and the Unicode 17 rule.

## Independent verification

- Every outline and horizontal metric in licensed Bravura 1.392 (3,693 glyphs)
  is checked against FontTools, plus sparse subset/remap and repeatability tests.
- An original OFL shaping fixture is checked against HarfBuzz for Latin
  ligatures/pairs, combining and stacked marks, Arabic joining, RTL positions,
  lam-alef, clusters, and exact logical-text recovery.
- Malformed/truncated data, invalid glyphs, unsupported operators, recursion,
  resource limits, and deterministic hostile mutations have refusal tests.
- Existing TrueType tests and renderer goldens remain required release gates.

Oracle scripts live in `scripts/font-oracles/` in the source repository.
FontTools and HarfBuzz are development references only; neither is a runtime
or build dependency. See [OpenType CFF](https://learn.microsoft.com/en-us/typography/opentype/spec/cff),
[Type 2 charstrings](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5177.Type2.pdf),
[GSUB](https://learn.microsoft.com/en-us/typography/opentype/spec/gsub),
[GPOS](https://learn.microsoft.com/en-us/typography/opentype/spec/gpos), and
[Unicode joining data](https://www.unicode.org/Public/17.0.0/ucd/ArabicShaping.txt).
