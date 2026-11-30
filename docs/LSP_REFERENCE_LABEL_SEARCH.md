# Reference-label references and highlights

The native `fmd-lsp` supports Find All References and document highlights for
Markdown reference labels. Put the caret in a definition's label, the second
label of a full reference, or the label of a collapsed or shortcut reference.
Links and images share the document's reference namespace.

For example:

```markdown
[Read the guide][manual] [manual][] ![Cover][manual]
[Other link][website]

[manual]: https://example.test/guide
[website]: https://example.test/guide
```

A reference request on `manual` returns the three uses of that label.
`context.includeDeclaration: true` also returns its definition. The `website`
label stays separate even though it has the same destination. Labels use the
parser's Unicode case folding and whitespace normalization, so `Straße` and
`STRASSE` belong to the same group.

## Operations and source ranges

- `textDocument/references` returns exact label ranges and the caller's original
  document URI. `context.includeDeclaration` is a required boolean. When true,
  every accepted definition with the selected key is included, including
  shadowed definitions. An unused label returns no references when false.
- `textDocument/documentHighlight` includes both uses and definitions. Uses have
  LSP kind `Read` (2), and definitions have kind `Write` (3). Multiple uses in one
  paragraph remain separate highlights.
- Ranges select labels without brackets, preserving the original source's
  UTF-16 coordinates, BOM, CRLF, supplementary Unicode characters, and spelling.
  Full-reference visible text and image alt text are not replaced or selected
  in place of their lookup label.

The parser supplies every identity and source location. Accepted references
inside lists, quotes, tables, footnotes (including dormant notes), and image alt
text participate. Code, math, raw HTML, escaped lookalikes, inline destinations,
and unresolved literal references do not become reference symbols.

## Navigation and ownership

Reference groups belong only to the selected document. The same label in another
open document is independent, and an unsynchronized unrelated buffer does not
block a local label query. The selected buffer must be synchronized. Accepted
changes immediately replace its inventory; closing the document removes it.
Queries never edit the buffer, read files, or fetch link destinations.

This uses the same label selection as [reference-label rename](LSP_REFERENCE_RENAME.md).
Go to Definition retains its existing destination-navigation behavior.
Find All References on a heading, an explicit inline destination, or the visible
text of a full reference continues to use
[heading-reference search](LSP_REFERENCE_SEARCH.md). A caret on a reference's
lookup label searches that label's uses, even when its destination is a heading.
[Footnote labels](LSP_FOOTNOTES.md) keep their separate case-sensitive identity.

The immutable `initializationOptions.profile` selects the grammar for the
inventory, including whether multiline code suppresses apparent reference uses.

## Bounds and incomplete locations

The provider accepts up to 2 MiB of source, examines at most 8192 parser-owned
reference occurrences, and returns at most 4096 locations. Reference responses
also bound the aggregate repeated URI data to 1 MiB. Exhaustion refuses the
whole request; it does not return an apparently complete prefix.

Some multiline labels crossing container prefixes have no single exact source
range. If any occurrence that would be returned has no exact location, the
request fails with `RequestFailed`. A noncontiguous definition may be excluded
when `includeDeclaration` is false; a noncontiguous use cannot be silently
omitted. Invalid positions or reference context return `InvalidParams`, and an
unsynchronized selected document returns `ContentModified`.

## Regression coverage

`src/bin/lsp/reference_usages_tests.rs` covers label identity, all link/image
forms, shadowed and unused definitions, original Unicode coordinates,
containers, literal exclusions, incomplete locations, and response limits.
`tests/lsp_reference_usages/mod.rs` exercises real framed requests through
profile selection, heading-navigation fallback, unrelated unsynchronized
documents, edits, recovery, request errors, and close.

```sh
cargo test --locked --features lsp --bin fmd-lsp
cargo test --locked --features lsp --test lsp_protocol_test
cargo test --locked --test parser_reference_labels
```

These new Rust regressions have not been executed in the implementation session:
the execution host became unavailable after baseline builds were killed under
resource pressure. Independent source review does not replace those runs.
