# CFF1 Type 2 computation

The CFF1 outline decoder supports deterministic Type 2 computation in both
name-keyed and CID-keyed OpenType fonts. Fonts that calculate drawing operands,
select subroutines, or exchange intermediate values through transient storage
can use the same `Font::cff_outline`, `Font::cff_glyph_bbox`, and strict subset
APIs as fonts with literal outlines. Subsetting resolves the computation into
ordinary unhinted drawing commands; the output remains deterministic,
subroutine-free OpenType CFF.

## Supported operators

The VM implements these 19 escaped operators in addition to its existing
drawing, hint, flex, and subroutine support:

| Purpose | Operators |
| --- | --- |
| Arithmetic | `abs`, `add`, `sub`, `div`, `neg`, `mul`, `sqrt` |
| Logic and comparison | `and`, `or`, `not`, `eq` |
| Conditional selection | `ifelse` |
| Argument stack | `drop`, `dup`, `exch`, `index`, `roll` |
| Transient storage | `put`, `get` |

Computational operators consume their operands from the top of the argument
stack. Values underneath remain available for subsequent operations, including
an optional width or partially assembled drawing command. Local and global
subroutines share the current glyph's argument stack and transient array.

`ifelse` chooses its first candidate when the comparison operands are equal.
Negative integer `index` operands copy the top value. `roll` rotates only the
selected top operands; zero selected operands are a no-op. Signed integer
shifts are reduced modulo the selected count before conversion to a host index,
including when a computed shift exceeds a 32-bit integer.

OpenType horizontal metrics remain authoritative. The decoder consumes optional
charstring widths at the appropriate stem, move, or endchar operation and returns
the glyph's validated `hmtx` advance and side bearing. It does not replace those
metrics with a computed charstring width.

The operator definitions follow Adobe
[Technical Note 5177, The Type 2 Charstring Format](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5177.Type2.pdf),
sections 4.4-4.7 and Appendix B.

## Bounds and refusals

The argument stack remains limited to 48 values. Each glyph starts with 32
uninitialized transient cells; initialized cells live only for that glyph,
including its subroutine calls. Reading a cell before writing it is refused.
The existing limits on subroutine depth, interpreter steps, stems, coordinates,
and emitted outline commands remain in force. Computation and operand pushes
consume the same 100,000-step per-glyph allowance as other instructions.

The VM refuses operand underflow, invalid or fractional indices/counts, out-of-
range transient access, division by zero, negative square roots, and nonfinite
arithmetic results with `SubsetErrorKind::Malformed`. A nonfinite result is
rejected immediately, even when a later instruction would discard it. Stack
growth and exhausted execution allowances produce `BudgetExceeded`. Errors
retain the CFF table, glyph, and charstring-offset context.

`random` remains an explicit `UnsupportedOperator` refusal, as do unsupported
reserved operators and the legacy `seac` composition form. This change does not
add CFF2, per-font-dictionary matrices, or nonstandard top FontMatrix support.
No dependencies, host font APIs, or global interpreter state are introduced.

## Independent fixtures and regression coverage

The original fixtures in
[`fmd-font/fonts/test-cff-computation`](../fmd-font/fonts/test-cff-computation/)
contain 24 mapped glyphs, one for each arithmetic, conditional, stack, storage,
or subroutine case. Each glyph draws a rectangle whose left edge is a separately
specified expected result. `FmdComputed.otf` computes that coordinate;
`FmdLiteral.otf` uses literal operands. Both are original test data distributed
under the [font crate's license](../fmd-font/LICENSE).

The Python generator builds the sfnt/CFF bytes independently of the Rust
encoder. Before writing either font, it compares glyph advances, bounds, mask
dimensions, and every raster pixel through Pillow's FreeType backend at sizes
64, 257, 1000, and 4000. Generation with FreeType 2.14.3 completed all 96
glyph/size comparisons.

FreeType 2.14.3 has a `roll` limitation when unrelated operands are below the
selected values: it rolls from the bottom of the stack. The independent roll
fixtures therefore calculate before placing their width on the stack. Separate
Rust whole-charstring tests cover the specification's top-of-stack behavior
with a pending width below the selected operands.

| Fixture | Bytes | SHA-256 |
| --- | ---: | --- |
| `FmdComputed.otf` | 1928 | `d9fc18d09cefe31271e8283a335bfd22070d95e711c6d412ad5ac9f541b1e318` |
| `FmdLiteral.otf` | 1704 | `415b8ec37a6990ae6b4a2fbbba906cfba1d23c03d8dfbeab346ae6784c9f821b` |

Regenerate with Python and Pillow installed:

```bash
python fmd-font/fonts/test-cff-computation/generate.py
```

Normal Rust tests use the checked-in bytes and need neither Python nor FreeType.
The integration cases compare decoded outlines to the independent literal font,
check sparse/full subset equality and round trips, and exercise concurrent glyph
decoding. Whole-charstring unit cases cover every operator's underflow, typed
arithmetic/index failures, large shifts, optional-width handling, subroutine
state, the operand limit, and execution fuel.

```bash
cargo test --locked -p fmd-font
cargo check --locked -p fmd-font --all-targets
cargo clippy --locked -p fmd-font --all-targets -- -D warnings
```
