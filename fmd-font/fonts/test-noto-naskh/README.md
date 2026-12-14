# Noto Naskh Arabic production-font fixture

`NotoNaskhArabic-Regular.ttf` is the complete, unchanged Noto Naskh Arabic
Regular version 2.004. It is a test-only face for the native shaper and its
consumers. The default font registry does not load it, and tests do not discover
installed fonts at runtime.

## Provenance and license

The 175,792-byte face was copied byte-for-byte from the provisioned host's
`/usr/share/fonts/truetype/noto/NotoNaskhArabic-Regular.ttf`. Its original name
table records copyright 2019–2020 Google LLC, version 2.004, and the Monotype
Design Team, David Williams and Mohamad Dakak as designers. The accompanying
distribution identifies the [Noto font project](https://github.com/googlei18n/noto-fonts)
as its source. The font contains 1,602 glyphs at 1,000 units per em.

The original outline, hinting, GSUB, GPOS, GDEF, naming and character-map tables
are preserved. No glyphs, lookups, features or metadata were removed or changed
to make the native implementation accept the fixture. The face is distributed
under the [SIL Open Font License 1.1](OFL.txt).

Font SHA-256:

```text
8c67eaa2f0086872628fc3f7f760386f83c8be5c5e9a1ba3a38891237b2ac7cb
```

## Independent default-feature references

`harfbuzz-reference.tsv` contains **60 cases** produced by HarfBuzz 10.2.0
with this exact face, Arabic script, default language, default features,
monotone-grapheme source clusters and an unhinted 1,000-unit scale. Features
are never disabled. The generator uses Python's standard library and the
declared `libharfbuzz.so.0`; it does not import the candidate implementation.

The corpus covers ordinary words, joining, lam-alef contexts, precomposed
and decomposed alef-hamza spellings, marks on different contextual parts,
three-letter ligatures, stacked/filtered marks, both shadda/vowel orders,
Arabic punctuation and Arabic-Indic/ASCII numbers. Each glyph records its ID,
original UTF-8 source range, advance and offset in visual order.

The five tab-separated fields are case ID, script, direction, exact source
text and semicolon-separated glyph records. Each glyph record contains:

```text
glyph ID, UTF-8 start, UTF-8 end, x advance, y advance, x offset, y offset
```

Regenerate or independently check the references with:

```sh
python3 fmd-font/fonts/test-noto-naskh/generate_harfbuzz.py
python3 fmd-font/fonts/test-noto-naskh/generate_harfbuzz.py --check
python3 fmd-font/fonts/test-noto-naskh/generate_harfbuzz.py --check --trace
```

The generator verifies the font checksum and exact HarfBuzz version before
shaping. `--trace` prints actual lookup changes and nested calls for focused
cases; its HarfBuzz callback always continues the original pipeline. This
independently confirms that the default cases exercise the mechanisms being
added, rather than merely selecting a feature that never changes any glyphs:

| Source | Observed default GSUB work |
| --- | --- |
| `أ` | Lookup 8 expands glyph 7 to 3 and 1401; lookup 9 recomposes them. |
| `إ` | Lookup 8 expands glyph 10 to 3 and 1403; lookup 9 recomposes them. |
| `لا` | Contextual lookup 14 invokes lookup 2 at both matched positions. |
| `بلا` | Contextual lookup 14 invokes lookup 3 at both matched positions. |
| `اللّٰه` | Lookup 9 combines the marks; lookup 16 forms the three-letter ligature while retaining that mark for positioning. |

The last case does not exercise lookup 17: the earlier default lookup 16 has
already consumed the relevant letters. The oracle retains the actual default
behavior instead of changing features to force a different path.

Reference TSV SHA-256:

```text
8d966263d4d1c0067223e602d148bd3c0c2475f5a4927de868251ef211f41698
```

## Source geometry and boundaries

Naskh's contextual lam-alef preserves distinct source clusters and two glyphs.
The alef part has zero advance but still has a real outline and visible ink.
The [native regression tests](../../tests/arabic_naskh_font.rs) preserve those
source boundaries, check caret/selection geometry against the independent
records, and send the production outlines through the actual rasterizer.
Raster checks verify placement and nonempty ink, not independent pixel parity.

The face includes selected ASCII punctuation, including `!`, but no Latin
letters, ASCII brackets or ASCII question mark. Those absent glyphs remain
explicit errors. Numeral-prefix characters such as U+0600 remain outside the
admitted source profile, even though the full font retains their contextual
lookups. This fixture does not establish universal font or script coverage.

Focused guards alter only temporary in-memory copies to verify typed refusal
of malformed contextual/multiple tables, unsupported contextual formats and
recursive lookup work. The committed font and independent positive references
remain unchanged. Rust tests consume the saved font and TSV directly;
HarfBuzz and Python are development-time oracle tools, not runtime dependencies.
