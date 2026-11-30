# Mathematics in HTML and EPUB

HTML renders supported TeX formulas as native MathML using the shared
`fmd-math` parser. EPUB uses the same MathML in its XHTML chapters. The output
does not need a JavaScript math renderer or a remote typesetting service.
Single-dollar inline formulas, inline display-style formulas and standalone
display blocks share this serializer.

## Dollar delimiters and currency

Single-dollar formulas keep dollar amounts in ordinary prose. A closing `$`
must not be followed by an ASCII digit, and neither delimiter may have ASCII
space, tab or a line ending immediately inside it. Valid numeric formulas such
as `$2+2=4$` still work; Unicode whitespace and nondigit suffixes retain their
existing interpretation.

An ineligible, unescaped single dollar outside a TeX group stops the current
candidate. This leaves the next formula available instead of swallowing
intervening prose, links or emphasis. For example:

```markdown
Screen of $5 million–$50 million. Thus $0.470 becomes **$0.260 of UFCF**.
Costs $5 and $x = 1$.
```

Only `x = 1` is mathematics in this example. Escaped dollars remain literal
math content. A complete, unescaped TeX group opened by a formula owns all
of its dollar signs, including prices and nested mathematical islands:

```markdown
The condition is $x=1\text{ if $n_1>0$ and $m^2=4$}$.
The cost is $\text{Price $5} + x$.
```

The complete outer formulas remain intact. Dollars inside these groups do
not activate Markdown links, images, emphasis or table separators. This
also applies to inline display-style `$$...$$` formulas and nested groups.
Escaped braces are literal content; an unmatched opening brace cannot hide
a later formula or intervening prose. For example, `Costs $5 {and **kept**
$x = 1$.` keeps the price literal, the word bold and the final formula intact.
Table parsing additionally preserves its conservative cell-boundary rules.

These rules apply to the native parser and its source-aware entry points.
The standalone interactive renderer uses the same dollar ownership while
preserving supported formulas as opaque source.

## Text inside mathematics

Text commands can contain mathematical conditions and nested formatting. Those
parts remain separate semantic MathML nodes, so the browser and reading system
receive the complete expression:

```markdown
$$
x=1\text{ if $n_1>0$ and $m^2=4$}
$$

$$
\textbf{Case $k_j$: \textit{positive} \& <proof>}
$$
```

The conditions `n_1>0` and `m^2=4` remain subscript, superscript and comparison
nodes inside the text box. Nested text fonts, underlining, colors, size changes
and explicit spaces such as `\hspace{2em}` keep their own markup. Literal text
and characters are escaped, so `<proof>` is displayed as text.

A mathematical island inside styled text resumes ordinary mathematical
alphabets. For example, `\textbf{Case $x$: positive}` has bold prose and a normal
mathematical `x`; the bold text resumes after the island. Explicit mathematical
font commands inside the island still apply normally.

An island also follows its mathematical context: scripts and fraction parts
retain their smaller styles. `$...$` uses text style and `$$...$$` uses display
style when the surrounding context is not already smaller. Style-sensitive
constructs such as `\mathchoice` therefore keep the same authored branch as
the vector math layout engine.

Ordinary literal text boxes retain the compact single-`mtext` output used
previously. Extra structural markup is used when flattening the text would
lose content, formatting, spacing or mathematical context. Buffered HTML,
streamed HTML, HTML fragments, browser adapters and single-document or book
EPUBs use the same implementation. [Explicit equation labels](DISPLAY_EQUATION_LABELS.md)
also use this shared text path.

## Validation

`cargo test -p fmd-math --test mathml_text_semantics` covers mathematical content
inside text, nested font restoration, math-island font resets, color and size
scope, explicit spacing, underlining, escaping, plain-output byte retention
and style-sensitive branches. The existing `mathml_box_check` suite includes
text-island formulas and compares their MathML atoms with the actual vector
layout's glyph atoms.

`cargo test --test mathml_text_semantics_test` exercises the public buffered,
streamed, fragment and browser adapter paths for single-dollar, inline
display-style and standalone display formulas. When Python 3 is installed, it
also independently inflates single-document and book EPUBs and parses their
chapter XML to verify that the formulas and nested styles survived packaging.

`cargo test --test parser_math_groups` covers nested dollar ownership, hidden
Markdown, enclosing links, formula pipes in table headers and rows, malformed
groups, original Unicode source spans and bounded recovery from thousands of
nested prices. `node --test tests/interactive_math_groups.test.mjs` checks the
same source-preservation behavior in the standalone interactive renderer.
