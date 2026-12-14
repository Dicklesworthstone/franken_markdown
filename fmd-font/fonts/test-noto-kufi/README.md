# Noto Kufi Arabic production-font fixture

`NotoKufiArabic-Regular.ttf` is the complete, unchanged Noto Kufi Arabic
Regular version 2.102. It is a test fixture for the native font shaper and its
consumers. The default renderer font registry does not load it, and the tests
do not discover installed fonts at runtime.

## Provenance and license

The 176,740-byte face was copied byte-for-byte from the provisioned host's
`/usr/share/fonts/truetype/noto/NotoKufiArabic-Regular.ttf`. Its original name
table records version 2.102, copyright 2019 Google LLC, and the Monotype Design
Team and David Williams as designers. The accompanying distribution identifies
the [Noto font project](https://github.com/googlei18n/noto-fonts) as its source.
The binary contains 733 glyphs at 1,000 units per em; its original outline,
hinting, GSUB, GPOS, GDEF, naming and character-map tables are preserved.

The face is distributed under the [SIL Open Font License 1.1](OFL.txt).
No glyphs, coverage records, lookup types, feature lists or font metadata were
changed to make the candidate implementation accept this fixture.

Font SHA-256:

```text
befb9d07506942ba2a7e0e85c65a24a76792c937d812bc80f1095d0f660cf330
```

## Independent references

`harfbuzz-reference.tsv` records **45 cases** from HarfBuzz 10.2.0 using this
exact full font. Every case uses the Arabic script, default language, default
features, monotone-grapheme source clusters and an unhinted 1,000-unit scale.
No feature is disabled, and the generator does not import the native shaper.

The corpus includes ordinary Arabic words and sentences, isolated and joined
letters, lam-alef forms, marks on both components of actual joined ligatures,
stacked upper/lower marks and filtering sets, both shadda/vowel source orders,
Arabic comma/semicolon/question mark, Arabic-Indic numerals and ASCII digits.
Each output glyph records its ID, original UTF-8 cluster range, advance and
offset. In this face an isolated `لا` remains two glyphs; the joined `بلا`
contains the actual lam-alef ligature. Both forms are retained in the corpus.

Regenerate or independently compare the oracle with:

```sh
python3 fmd-font/fonts/test-noto-kufi/generate_harfbuzz.py
python3 fmd-font/fonts/test-noto-kufi/generate_harfbuzz.py --check
```

Generation requires Python 3 and the declared `libharfbuzz.so.0` version.
The generator first checks the full-font checksum and never writes the font.
The Rust regression suite consumes the committed bytes and TSV directly;
HarfBuzz and Python are development-time oracle tools, not runtime dependencies.

Reference TSV SHA-256:

```text
911087c5666fde2de9dfa4067b62b820f2c3ee74c5a386332b2f5dc0f98ef2cd
```

## Coverage boundaries

The font's ASCII character map contains only space and digits. It does not
provide Latin letters or ASCII brackets/punctuation. The native regression
suite preserves explicit missing-glyph errors for those inputs instead of
inventing outlines or substituting another face.

The [production-font tests](../../tests/arabic_production_font.rs) compare all
saved shaping records, retain source-aware caret and selection behavior for
ligatures and marks, and send the real production outlines through the native
rasterizer. The mask checks establish retained glyph placement and nonempty
ink; they are not an independent pixel-equivalence claim. This fixture qualifies
the exercised mechanisms in one pinned face, not arbitrary fonts or complete
Unicode script support.
