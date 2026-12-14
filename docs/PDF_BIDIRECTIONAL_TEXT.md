# Bidirectional prose in PDF

The PDF renderer recognizes directional text in prose, headings, list items and
blockquotes and uses the bounded Latin/basic Arabic paragraph profile from
`fmd-font`. It resolves the complete logical paragraph before line breaking,
then shapes and visually reorders each final line. An authored hard break keeps
the enclosing paragraph's direction and natural interword spacing.

## Supplying fonts

Applications provide font bytes through the existing `PdfOptions::font_assets`
fields. Every font slot used by directional text must cover its source and use
OpenType mechanisms supported by `fmd-font`. Regular, bold, italic and bold
italic text may require separate supplied faces. The engine does not discover
system fonts or download an Arabic font.

```rust
use franken_markdown::{FontAssets, PdfOptions, render_pdf};

// The host obtains and qualifies these bytes before rendering.
fn render_with_face(markdown: &str, face: Vec<u8>)
    -> Result<Vec<u8>, franken_markdown::RenderError>
{
    let options = PdfOptions {
        font_assets: FontAssets {
            body_regular: Some(face),
            ..FontAssets::default()
        },
        ..PdfOptions::default()
    };
    render_pdf(markdown, &options)
}
```

The first strong character determines the base direction. Ordinary Latin,
Greek, Cyrillic and CJK paragraphs keep their existing renderer path. Arabic
digits and marks, directional controls, and Unicode 17 strong RTL characters
trigger directional admission. Detection includes presentation forms and
supplementary scripts, so unsupported RTL text receives an error instead of
silently passing through left-to-right fallback.

## Layout and PDF output

The Knuth-Plass paragraph breaker measures shaped words and keeps their
retained clusters intact during emergency splitting. Final line shaping uses
the complete paragraph's directional and script context, retaining actual
glyph IDs, advances and mark offsets through font subsetting and painting.
Each final line is checked at its requested font size against the available
width; a bounded fitting retry can break only between retained clusters.
Provisional measurement and every retry share one shaping budget.
The directional path disables synthetic hyphenation and letter-width
expansion; supported interword justification remains bounded.

Styled words and links keep their logical source ownership while their paint
coordinates follow visual order. PDF link annotations use those final
positions. A line's `/ActualText` retains its logical reading text, including
original punctuation rather than mirrored glyph spelling. PDF viewers and
extractors may apply their own directional processing to that reading text;
the renderer does not promise byte-identical extraction from every viewer.
Paragraph direction does not mirror page margins or list-marker placement.

Failure returns no partially rendered PDF. The verification text-layer API
uses the same admission and layout rules as publication.

## Current boundaries

This is a bounded native paragraph adapter, not full Unicode script support.
Its admitted repertoire is the Latin/basic Arabic profile documented by
`fmd-font::text_run::bidi::BidiParagraph`. Explicit embeddings and isolates,
unknown scripts, missing glyphs, unsupported OpenType lookups and exceeded
shaping budgets remain errors.
The paragraph limit is 65,536 scalars; each shaped word and physical line
also obeys the narrower 4,096-scalar shaping limit.

Directional table cells, fenced code, table-of-contents entries, running
headers/footers and SVG text do not yet have paragraph-aware integration and
are explicitly refused. Within directional prose, inline images, formulas,
discretionary controls and generated superscript footnote citations remain
outside the profile. An Arabic word must retain one font face, and a shaping
cluster cannot cross a style or link boundary. Complete words may use different
styles and links.

The independent fixtures qualify the supported shaping mechanisms and PDF
integration. They do not establish compatibility with arbitrary Arabic fonts.
The native shaper also qualifies the unchanged Noto Kufi Arabic Regular v2.102
and Noto Naskh Arabic Regular v2.004 faces against 45 and 60 independent
default-feature HarfBuzz cases. Their full fonts are test fixtures and are not
added to the bundled PDF font registry; applications supply the bytes through
`font_assets`. Noto Sans Arabic and DejaVu Sans still require additional
GSUB/GPOS mechanisms. No font features are silently disabled to admit a face.

## Evidence

`tests/pdf_bidi_text.rs` checks actual PDF glyph operators against seven saved
independent HarfBuzz cases, including marks, Arabic-Indic numbers and mirrored
punctuation. Separate narrow-row cases preserve required lam-alef clusters
and stacked Arabic marks. The suite also exercises wrapping, source text,
styled links, multiple pages, authored hard breaks,
deterministic emit modes and matching render/verification refusals. Existing
PDF composition and positioning regressions cover the unchanged ordinary
text path. These are native checks, not generated WASM or browser qualification.

`tests/production_arabic_consumers.rs` also renders nine independent HarfBuzz
cases with each complete production Kufi and Naskh face. It checks actual PDF
glyph positions, including zero-advance parts and mark offsets, plus the exact
logical text in `ActualText` and the verification layer. The same cases also
exercise native Flow; no font tables or features are changed for these checks.
