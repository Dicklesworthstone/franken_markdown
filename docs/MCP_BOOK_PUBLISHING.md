# Multi-document publishing over MCP

`fmd.render_book` sends an explicitly supplied Markdown collection through the
existing book engine. It produces a continuous PDF book, a multi-chapter EPUB,
a complete HTML-site ZIP, or all three from the same parsed book. No filesystem
or network access is performed. The native `mcp` feature is required; the core,
WASM feature graph, existing tools and single-document output APIs are unchanged.

Recoverable parser findings accompany publication in a separate
`sourceDiagnostics` object when present. Work/depth fallbacks, malformed
references, and unclosed fences therefore remain visible for PDF, EPUB, site,
and combined requests. The report belongs to the same parsed revision as the
artifacts, with explicit expanded-chapter byte coordinates; it is separate from
link validation. See [BOOK_SOURCE_DIAGNOSTICS.md](BOOK_SOURCE_DIAGNOSTICS.md).

## Request

Send this object as the `params` of an MCP `tools/call` request:

```json
{
  "name": "fmd.render_book",
  "arguments": {
    "chapters": [
      {"path": "guide/intro.md", "markdown": "# Introduction\n\n{{#include ../parts/body.md}}\n\n[Next](../next.md#next)"},
      {"path": "next.md", "markdown": "# Next\n\n[Back](guide/intro.md#introduction)"}
    ],
    "includeSources": [
      {"path": "parts/body.md", "markdown": "Reusable **content**."}
    ],
    "to": "all",
    "title": "Manual",
    "pageNumbers": true,
    "customCss": ".fmd { line-height: 1.5; }",
    "maxOutputBytes": 16777216
  }
}
```

Chapter array order is reading order, not lexical filename order. Include-only
sources do not become chapters, EPUB spine items or site pages. The shared
`BookRenderer::from_sources` owns relative paths, includes, selectors, cycles,
expansion limits, chapter-local notes and chapter-link canonicalization. Paths
are logical source names, not permission to read a similarly named host file.
Missing includes, duplicate normalized paths and output collisions are errors;
the adapter never falls back to the filesystem or returns a partial book.

Set `profile` to `"commonmark-gfm"` or `"gfm-plus"` to select the Markdown
dialect for the whole edition. The selection reaches include discovery,
chapter parsing, navigation validation and every requested output. It is
applied before parsing rather than used to rewrite an AST from another grammar.
For example, a code span crossing a definition-list-shaped line stays one code
span in CommonMark/GFM, including when it contains apparent include syntax.
Omitting `profile` preserves the existing default. `fmd.verify_book` accepts the
same option; use it with the same source set when diagnosing a `strictLinks`
failure. Unknown names and non-string values are rejected before expansion.

Set `smartPunctuation: true` to use curly quotes and apostrophes, en/em dashes
and ellipses throughout the edition. This is a source option shared by PDF,
EPUB and site output, including included Markdown. The engine applies it before
deriving chapter titles and heading IDs, then keeps links attached to their
original heading or note even when transformed headings collide. Escaped and
entity-authored punctuation stays literal; code, math, raw HTML prose, external
URLs and image destinations retain their original content. Parser diagnostics
and link locations retain their source coordinates. Use the same flag with
`fmd.verify_book` and `strictLinks` to check the exact publication. Omission and
`false` retain existing output; other JSON types, including `null`, are refused.

Links and images inside an included source resolve from that source's directory,
including nested includes, selected lines/anchors, reference definitions and
supported HTML URL attributes. If `guide/intro.md` includes `parts/body.md`,
`![Plot](plot.svg)` in that fragment uses the explicit image key
`parts/plot.svg`; `[Next](next.md#setup)` targets `parts/next.md#setup`.
Fragment-only links such as `#setup` still address the containing chapter.
Path rebasing preserves the text of code examples, labels and titles. A destination
that escapes the defining source's logical root stays outside that root after
expansion and cannot capture an unrelated chapter or image in the receiving
directory. `fmd.verify_book` checks the same origin-aware expanded links.

`to` is `pdf` (default), `epub`, `site`, or `all`. For `all`, output order is
PDF, EPUB, site ZIP. Shared `images` and `fonts` use the existing MCP resource
schema: explicit base64 payloads, book-relative image keys, canonical font slots
and optional font weights. Their byte storage is transferred between format
options rather than duplicated for each output.

The existing PDF option parser supplies paper/margins, base/heading/table sizes,
font scale, language, microtypography, pagination, contents, running text and
explicit metadata timestamps. HTML/EPUB use the existing theme and stylesheet
parser. An explicitly empty `customCss` is preserved. Options must have a real
consumer in at least one requested output: PDF-only options are rejected for
EPUB/site, and HTML-only options are rejected for PDF. EPUB does not accept
raw-HTML pass-through or HTML font-container selection. `pdfA: "2b"` and optional
`pdfAStrict: true` select the chapter-aware archival writer for `pdf` or `all`;
see `BOOK_PDFA.md`. Both fields are rejected for EPUB/site-only requests, even
when explicitly off. Interactive HTML is not offered by this tool.

## Result and limits

The MCP text-content item contains a JSON object with schema
`fmd-mcp-book-publication-v1`, chapter count, original Markdown `sourceBytes`,
aggregate `artifactBytes`, and an `outputs` array. Each output contains `format`,
`mimeType`, `encoding` (`base64`), raw `bytes`, and `data`. Decode `data` once to
obtain the artifact. The site ZIP includes the book engine's landing page,
chapter pages, navigation and offline search. No `out` path is accepted.
An enabled archival PDF additionally reports `pdfA: "2b"` and `pdfAStrict` in
its output entry. These describe emission settings, not a conformance result.
Omitted/OFF preserves the original receipt; EPUB/site entries never acquire
PDF-specific metadata.

Recoverable PDF fidelity findings appear in a `warnings` array on the PDF output
entry and alongside the outer MCP `content`/`isError` fields. Each warning has a
stable `code` and human-readable `message`. Missing images, unavailable glyphs,
math/shaping fallbacks and nonstrict pagination fallbacks describe the exact
chapter-aware PDF emission. EPUB/site members never inherit these PDF warnings.
Parser findings retain their separate `sourceDiagnostics` report and chapter
coordinates. Empty warning arrays are omitted; artifact bytes and existing
receipt fields retain their meaning.

At most 4096 total chapter/include sources and 4096 UTF-8 bytes per path are
admitted. Source text plus logical path bytes share the lower of the server's
input limit and 64 MiB. These checks run before copying source strings. The
book core separately enforces its existing expansion depth, resolution, copy
and expanded-source limits. MCP's existing font/image admission is retained.

`maxOutputBytes` limits the combined raw artifact bytes before base64 encoding:
default 16 MiB, maximum 32 MiB, minimum one byte. Each completed native artifact
is checked before encoding. This is not an allocation or CPU-time quota inside
the synchronous renderer. Any failure returns an error instead of a partial
multi-output success. No output is written or published remotely.

## Verification status

Thirteen new Rust integration tests exercise the real public MCP dispatcher and
book renderers, including byte parity for all formats, source ordering,
transclusion, relative image resources, custom geometry and metadata, empty CSS,
invalid options/sources, deterministic receipts, discovery and aggregate limits.
Existing discovery tests now require the additional tool and preserve all five
previous tool names.

Rust/Cargo/rustfmt and an admitted DSR/RCH host were unavailable in the authoring
environment. The tests have **not run**. Source hash, lexical/delimiter,
whitespace and JSON-fixture checks do not establish a passing Rust build or a
rendered artifact. No GitHub Actions workflow was used.

Run through the project's admitted build environment:

```sh
cargo test --locked --features mcp --test mcp_book_test --test mcp_test
cargo check --locked --all-targets --features mcp
cargo clippy --locked --all-targets --features mcp -- -D warnings
cargo build --locked --no-default-features
cargo fmt --check
```
