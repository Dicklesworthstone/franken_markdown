# Paired punctuation and Arabic-Indic fixture

`FmdBidi.ttf` extends the project's original
[`FmdShaping.ttf`](../test-shaping/README.md) with distinct original outlines and
advances for ASCII punctuation, ASCII digits and Arabic-Indic digits. It retains
the original face's Arabic joining and mark attachment and adds Arabic numeral
kerning. The existing face and its saved references remain unchanged.

Copyright 2026 FrankenMarkdown contributors. No Reserved Font Names.
The face and its source are licensed under the
[SIL Open Font License 1.1](../test-shaping/OFL.txt). No system fonts, external
font assets or new production dependencies are used.

Run `python3 fmd-font/fonts/test-bidi/generate.py` from the repository root to
reproduce the face and both reference files. Generation uses FontTools and the
development host's independent `libfribidi.so.0` and `libharfbuzz.so.0` libraries;
the Rust tests require neither library nor Python.

`fribidi-reference.tsv` contains 78 explicit-base cases from GNU FriBidi 1.0.16:
resolved scalar levels and visual-to-logical scalar order. Cases cover all N0
resolution branches, nested/mismatched/unmatched brackets, ASCII comparison
signs, Arabic-Indic numerals, mixed Latin/numeral script runs and edge spaces.
The test compares actual native shaping cluster order as well as resolution.

`harfbuzz-reference.tsv` contains 16 HarfBuzz 10.2.0 results: glyph IDs, original
UTF-8 ranges, advances and offsets. These include all eight mirrored ASCII
characters, attached Arabic marks, numeral order, Arabic numeral kerning and a
Latin control. The asymmetric punctuation outlines and unequal advances also
make an unmirrored glyph produce different coverage and measured width.

The 63/64-open-bracket boundary uses the normative
[Unicode 17 UAX #9 BD16 rule](https://www.unicode.org/reports/tr9/tr9-51.html#BD16),
which discards the complete pairing list on overflow. FriBidi 1.0.16 retains
earlier pairs for the tested depth-64 input, so its output is explicitly not
used as that boundary's expected result. This difference is preserved in the
regression instead of weakening the normative rule. ASCII bracket membership
and mirrored counterparts follow Unicode 17
[BidiBrackets.txt](https://www.unicode.org/Public/17.0.0/ucd/BidiBrackets.txt) and
[BidiMirroring.txt](https://www.unicode.org/Public/17.0.0/ucd/BidiMirroring.txt).

Fixture SHA-256 values:

- Face: `d598c5915b9a84c778b3e352b99d62d90c9b476ac9500e3f095ab25a969a890e`
- FriBidi vectors: `c2bb8a9287f7caae4fa996b74df30aca5ed039a89568344f2a0c439597e7e274`
- HarfBuzz vectors: `109852af40794380304bedae42fae526d3f3390d6e5828507d446339df979e2d`

## Wrapped paragraph reference

`paragraph-reference.tsv` adds 560 GNU FriBidi 1.0.16 cases for physical lines
selected from already-resolved paragraphs. Run `generate_paragraph.py` to
regenerate only these vectors. It calls `fribidi_get_par_embedding_levels_ex`
with bracket types, then `fribidi_reorder_line` for both sides of every scalar
split in 18 paragraphs, with both base directions. The stored paragraph levels,
per-line levels and visual source order distinguish retained number/bracket
context from resolving each substring as a new paragraph. The corpus has no
combining marks, so reorder flags are zero; existing shaping fixtures continue
to qualify actual mark placement.

Run `cargo test -p fmd-font --no-default-features --test bidi_paragraph` for the
public consumer tests, including original paragraph offsets after wrapping,
empty lines, script itemization, independent line/paragraph admission bounds,
and shared OpenType work exhaustion.
