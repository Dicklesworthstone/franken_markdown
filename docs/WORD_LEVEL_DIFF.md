# Word-level document comparisons

Native HTML reviews and aggregate diff counts, the Rust `compute_diff` API, browser `semanticDiff`/HTML review methods, and MCP HTML comparisons share the same prose differ.

Changing:

> The quick brown fox jumps over the lazy dog.

to:

> The quick red fox jumps over the lazy dog.

now reports one deleted word and one inserted word. The review highlights **brown** and **red** while retaining the surrounding sentence. Previously, an ordinary paragraph was one text node, so this edit counted and highlighted all nine words.

## Use the existing comparison commands

```sh
fmd diff before.md after.md --out review.html
fmd diff before.md after.md --json
```

The same behavior is available through `franken_markdown::diff::compute_diff`, `DocumentDiff::to_html_with_options`, browser `semanticDiff` and `renderSemanticDiffHtml` (including their profiled forms), and MCP `fmd.diff` with `format: "html"`. Their public change variants and JSON schemas are unchanged. Browser packages need to be rebuilt to include the updated native implementation.

The separate `diff_documents`/`report_json` engine and MCP's default `format: "json"` keep their existing block-change taxonomy and whitespace-normalized semantics. They do not expose these aggregate word counts.

Paragraphs and headings receive word-level refinement, including text nested inside emphasis, bold, strikethrough, and links. A link retains its original destination, title, and nested styles. HTML highlights stay inside the authored container: editing a link label does not turn one link into several tab stops, and separate adjacent authored links remain separate.

Changing formatting, a URL, or a link title remains a real edit even when the label's letters are unchanged. Equal words match only when their complete enclosing style and link context also matches.

## Preserve each revision

Words are maximal non-whitespace text runs. This follows the comparison's existing word-count convention; it does not add language-specific word segmentation. Non-whitespace sequences, including joined emoji and combining marks attached to words, stay intact. Boundaries follow Unicode whitespace transitions, not a grapheme-segmentation algorithm. Unicode spelling is not normalized.

Spaces, tabs, nonbreaking spaces, and source line-break objects remain exact. Whitespace-only edits remain visible in the comparison but add no inserted or deleted words. Whitespace is kept separately from word alignment so repeated spaces cannot displace a better match between actual words.

Inline code, math, images, raw HTML tokens, and footnote references remain whole objects. Code and math payloads are never split into prose words for highlighting. A changed raw HTML tag keeps the established complete-inline comparison path, so review markup cannot cross an authored HTML boundary. Unchanged HTML scopes around edited words keep their original styling.

Original before/after blocks remain stored unchanged in `DiffBlock::Modified`. Its `inline_diff` contains the refined fragments; adjacent text fragments may coalesce. The HTML renderer first verifies that those fragments reproduce the original leaf text and contexts, then places decorations on that original tree.

## Bounded work and fallback

Each pair of inline blocks admits at most 65,536 combined tokens, 131,072 source nodes, 8 MiB of string payload, 8,192 distinct style/link contexts, and 128 levels of nested context. Exact borrowed payloads are interned before alignment, so comparisons inside the existing bounded LCS/Myers search use integer identities even for long similar words.

Owned refined output is limited to 262,144 nodes and 16 MiB of string payload, including repeated link attributes. If admission fails, the existing whole-inline comparison retains both complete revisions and computes its ordinary counters. An interrupted refinement cannot publish partial content or partial statistics. If bounded sequence search cannot find a complete alignment, its existing unmatched-region fallback still preserves every token.

## Regression coverage

`tests/diff_words.rs` exercises plain and styled one-word edits, link-label edits, changed URLs/titles/styles, exact Unicode and whitespace replay, opaque objects, large prose, and input/output admission limits. Its independent insert/delete-distance oracle checks every pair of word sequences up to length four over a three-word alphabet.

`tests/diff_html_test.rs` checks real revision anchors, original link boundaries, nested styles, footnotes inside links, unsafe URLs, escaped attributes, and unchanged/changed raw HTML scopes. The independent Python HTML check also rejects crossing or unclosed tags, which catches review markers inserted across an open HTML container.
