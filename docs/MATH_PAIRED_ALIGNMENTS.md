# Paired equation alignments

The shared math engine supports `alignedat`, `alignat*`, and `split` in native
outlined mathematics and semantic MathML. Markdown HTML, PDF, SVG, EPUB, and
Flow use this same parser and layout engine.

```tex
\begin{alignedat}{2}
  a &= b &\quad c &= d \\
  x+y &= 1 & u &= v+w
\end{alignedat}
```

`alignedat` and the unnumbered `alignat*` require a braced decimal count from
1 through 128. The count specifies pairs of columns: each pair aligns its
left cell to the right and its right cell to the left. Each row may contain
at most twice the declared number of cells. Shorter rows and trailing `\\`
are accepted. Declaring unused pairs does not add empty space or allocate
unused cells.

These environments add no automatic horizontal space between pairs. Add
`\quad`, `\qquad`, or another supported spacing command where needed. Their
cells use display math style, preserve relation spacing at the alignment
point, and share the existing row-spacing and tall-cell clearance rules.
Changing the containing display width does not stretch the gaps between
their columns.

`split` provides one pair without a count argument. It is useful inside an
unnumbered equation or another supported math construction:

```tex
\begin{equation*}
  \begin{split}
    a &= b+c \\
      &= d
  \end{split}
\end{equation*}
```

The engine accepts nested `alignedat` and `split` grids, including inside
delimiters. `alignat*` follows the existing `align*` display behavior in the
TexText surface: it ends the surrounding text line and cannot appear in a
restricted `\text{...}` box. Native math-mode entry points accept these grids
in the same contexts as the established alignment environments.

## Semantics and limits

The count must be a complete literal integer. Surrounding whitespace and
leading zeros are accepted; zero, negative or fractional counts, arithmetic,
control sequences, missing braces, and values above 128 are rejected.
Optional placement arguments such as `[t]` are outside this slice.
An extra alignment tab reports its original source byte offset. Mismatched
end names and unclosed environments also fail the complete formula.

Numbered `alignat` remains explicitly unsupported, as do automatic equation
numbering and per-row tags. A supported outer `\tag` or `\tag*` still labels
the whole standalone display. The existing input-byte, nesting, macro-work,
glyph, and drawn-path budgets apply to the entire formula, including all
rows and any outer tag. Host renderers retain their complete-source fallback
for unsupported, malformed, or over-budget mathematics.

The public `NodeKind::Environment` shape is unchanged. Its existing `spec`
field stores the pair count, and all cells and emitted native primitives keep
their original source spans, including Unicode text and macro call sites.

MathML emits display-style tables with alternating right/left cell alignment
and zero horizontal column spacing. Both legacy MathML attributes and CSS
cell alignment are emitted for EPUB readers and MathML Core browsers. This
specialization applies only to the three new environments; existing
environment serialization and grid settings are retained.

The alignment-pair and author-controlled-spacing conventions follow the
[AMS amsmath User's Guide](https://mirrors.ctan.org/macros/latex/required/amsmath/amsldoc.pdf).

## Verification

The focused native suite is `fmd-math/tests/paired_alignments.rs`. It covers
counts, row limits, exact source spans, nested grids, measured column geometry,
authored spacing, tall rows, macro provenance, display-style propagation,
MathML, existing serialization bytes, text display boundaries, numbered
environment refusal, and whole-formula resource limits.

`tests/math_paired_alignments.rs` checks shared HTML, PDF, SVG, and Flow
behavior, including narrow containers, exact reading source, and fallback.
`tests/epub/paired_alignments.rs` checks packaged semantic MathML through the
EPUB harness.

Run the focused native suite with:

```sh
cargo test -p fmd-math --test paired_alignments
cargo test --test math_paired_alignments
cargo test --test epub_test paired_alignments
```
