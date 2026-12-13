# Persistent flow/editor sessions

The `./flow` entry point connects JavaScript to the Rust transactional editor,
measured display lists, font-run cache, hit testing and asset lifecycle. It uses
the same initialized WASM instance as the HTML/PDF APIs. Rebuild the generated
`pkg/` alongside these wrappers: an older binary is rejected with
`UNSUPPORTED_WASM_PACKAGE`, not silently substituted with estimated layout.

```js
import { createFlowSession } from "@franken-suite/franken-markdown/flow";

const editor = await createFlowSession(
  "# Guide\n\n**Bold** and [a link](#guide).",
  { font: "sans", viewportWidth: 360 }
);
try {
  const before = editor.token;
  // These offsets are UTF-16 source indices, just like textarea.selectionStart.
  editor.edit(0, 0, "Introduction\n\n", {
    expectedRevision: before.revision
  });
  editor.reflow({ viewportWidth: 720 }, editor.token);

  // A page contains real glyph/cluster data, not HTML or a screenshot.
  const page = editor.snapshot({ limit: 512, glyphs: true });
  for (const item of page.items) {
    if (item.kind === "text" && item.fontRun) {
      // Install precisely the face identified by each actual glyph's fontId.
      const fontBytes = editor.fontBytes(item.fontRun.fontId);
      // Host drawing code consumes item.bounds and item.fontRun.glyphs.
    }
  }
  const hit = editor.hitTest(20, 30, page);
  // hit.linkTarget is data for the host's authorization/navigation layer.
  console.log(hit);
} finally {
  editor.dispose();
}
```

## Authoring dialect

Pass `profile: "commonmark-gfm"` or `profile: "gfm-plus"` when creating a
direct or worker session to select the same grammar supported by document
rendering. The choice is immutable: `editor.profile` reports it, and source
edits, reflows, image discovery and HTML/PDF/EPUB/SVG publications retain it.
Create a new session to change dialect. Export options cannot override the
preview's grammar.

```js
const editor = await createFlowSession(source, {
  profile: "commonmark-gfm", viewportWidth: 720
});
const preview = editor.snapshot();
const publication = await editor.exportDocument("html", {}, editor.token);
console.assert(preview.profile === editor.profile);
console.assert(publication.profile === editor.profile);
editor.dispose();
```

Omitting `profile` preserves the existing extended grammar and the legacy native
constructor. Explicit profiles require the generated `FmdFlowSession.withProfile`
binding; an older binary fails with `UNSUPPORTED_WASM_PACKAGE`. Profiled native
pages and publications carry the selected `profile`, and mismatched metadata is
rejected before exposing a response. Each publication must also receive the
matching dialect acknowledgment from its document renderer; the session cannot
supply that acknowledgment on an older renderer's behalf. Missing or mismatched
renderer acknowledgments fail with `UNSUPPORTED_WASM_PACKAGE`, including within
multi-format publications. The authoring dialect does not expand the bundled
text shaper's script coverage or grant access to images or files.

## Source-aware smart punctuation

Set `smartPunctuation: true` when creating a direct or worker session to preview
typographic quotes, apostrophes, dashes and ellipses. The native parser preserves
punctuation written with Markdown escapes or character references, as well as
literal code, URLs and raw markup. The retained Markdown is unchanged: edits
and `copySource` continue to use original source coordinates, while reading and
text selection expose the rendered text.

```js
const editor = await createFlowSession(source, {
  smartPunctuation: true, profile: "commonmark-gfm", viewportWidth: 720
});
try {
  const preview = editor.snapshot();
  const publication = await editor.exportDocument("pdf", {}, editor.token);
  const verified = await editor.verifyPdf({}, editor.token);
  console.assert(editor.smartPunctuation && preview.smartPunctuation);
  console.assert(publication.smartPunctuation && verified.report.smartPunctuation);
} finally {
  editor.dispose();
}
```

The policy is immutable within a session. Source edits, asset reloads and layout
changes retain it; HTML, PDF, EPUB, SVG and verification inherit it automatically.
Publication options cannot override the preview's source policy. The Flow editor
offers a **Smart punctuation** checkbox; applying a change creates a replacement
preview and retires previous downloads and proofs. Source-only and portable
projects retain the applied choice.

Omission and `false` retain the existing constructors and output. Explicit `true`
requires the additive eight-argument `FmdFlowSession.withSourceOptions` binding
and its boolean `smartPunctuation` getter. Native pages and publications include
`smartPunctuation: true` only when enabled. Direct and worker adapters check those
acknowledgments against the captured session before exposing a result, including
delta snapshots and the complete PDF-verification report. See
[source-aware typography](SMART_PUNCTUATION.md) for other supported surfaces.

## Coordinates and optimistic transactions

`revision`, `layoutRevision`, request IDs and font IDs are **decimal strings**;
input identities also accept `bigint`. JavaScript `Number` identities are
rejected so values above 2^53 cannot round to another document or resource.

`edit` uses UTF-16 source indices. `editBytes` uses UTF-8 source bytes. Both
require `expectedRevision`; invalid boundaries, unpaired JS surrogates and
mid-surrogate selections are rejected. Failed edits keep the previous source,
asset state, display and revisions. Identical source replacements are no-ops.

`hitTest` and `selectText` require the token of the **display actually shown**.
A resize or asset completion changes `layoutRevision`, so an old click cannot
be interpreted against new geometry. Their text offsets are local to one
rendered text fragment. `enclosingSourceSpan` is a top-level Markdown envelope,
not an invented exact inline mapping. `copySource(startByte, endByte, revision)`
and `selectText(...).text` are deliberately separate copy operations.

## Paged drawing and accessibility output

`snapshot`, `readingOrder` and `pendingAssets` return schema-version-one pages
with `offset`, `total`, `nextOffset`, `revision` and `layoutRevision`. Drawing
items include text/glyph runs, image references, vector decorations, filled or
stroked paths and heading or link anchors. Reading nodes retain table row/cell roles and hierarchy.

Display and inline math are typeset by the shared `fmd_math` engine into bounded `path`
primitives, including real font outlines, fraction bars, roots and formula
colors. Commands are absolute M/L/Q/C/Z contours with nonzero fill; `fill` is
either null (use `colorRole`) or explicit RGBA in 0..1. The primitive carries
the original enclosing source span. Each path is limited to 65,536 commands,
and the shared math/diagram display to 262,144 path commands. Canvas details are in `CANVAS.md`.
Text lines with measured font metrics carry `baselineY` on text items, including
mixed text/math, optional CJK lines and diagram labels. Canvas validates and uses that native
coordinate rather than inferring placement from the expanded line height.
Absent/null baselines retain the older text presentation policy.
Inline fallback text exposes a bounded, nonempty `mathFallback` reason and keeps
the complete literal source. The `math` reading leaf retains block TeX, while
`inlineRuns[].math` identifies exact TeX ranges as `"inline"` or `"display"`
within continuous prose. Search and copying preserve those source characters
without inventing selectable formula glyph clusters. Rebuild the generated
package and update the consumer together: schema 1's additive math capabilities
require both sides. Older consumers may ignore inline metadata and explicit
baselines; they do not provide mixed-line math fidelity.

Pages default to 512 entries, accept at most 2048, and serialize at most 16 MiB.
Use a smaller page or `glyphs: false` when the serializer reports
`SNAPSHOT_TOO_LARGE`. `editor.pages({ limit, glyphs })` iterates drawing pages
under one captured token; an intervening edit or resize makes it throw instead
of mixing snapshots. Do not collect the entire iterator for a virtualized view.

## Explicit image ownership

The renderer never fetches images or follows links. Hosts validate destinations,
permissions, content and decoding before submitting a pending request:

```js
const pending = editor.pendingAssets({ limit: 2048 });
for (const request of pending.requests) {
  const decoded = await loadAuthorizedImage(request.url); // application policy
  editor.provideAsset({
    requestId: request.id,
    generation: request.generation,
    width: decoded.width,
    height: decoded.height,
    bytes: decoded.bytes // optional Uint8Array; omit for dimension-only results
  });
}
```

A source edit during that `await` makes the old result stale. Resizing does not
invalidate other outstanding requests. Invalid results remain pending. Reload
external resources with `reloadAssets(editor.revision)` when bytes, base URI or
authorization changes. Source edits discard assets by default; `reuseAssets:
true` explicitly attests that the host has verified the resource context and
bytes are unchanged. Retrieval through `assetBytes(id, revision)` is generation
checked; `null` means a known dimension-only result. Bytes returned to JS are
owned copies. Stop presenting old snapshots immediately when authorization is
revoked, including when a refresh transaction fails.

## Safe HTML and inline image layout

Supported raw HTML uses the shared native lowering path. Headings, lists,
blockquotes, details summaries, tables, emphasis, code, links, line breaks and
images become ordinary Flow content. Table `rowspan` and `colspan` retain one
logical owner across their complete grid rectangle. The measured preview plans
row heights from final cell wrapping, images and mathematics before painting;
covered slots emit no duplicate text, border or accessibility cell. Prepared
continuation rows participate even when only the first source batch has emitted.
Reading cells carry optional `rowSpan` and `columnSpan` counts, and the reader
uses native table span attributes. Native HTML's 65,534-row positive-`rowspan`
limit still applies to the DOM reader for extremely large resolved row groups;
the measured preview retains the complete admitted extent. Unsupported markup
remains inert; this API does not execute HTML.

Every lowered child retains its original enclosing Markdown source span.
Source Copy returns the original markup. Original Markdown heading IDs and
compatibility aliases remain reserved when HTML introduces additional headings.
Both the original and normalized trees are audited against the session's limits;
cumulative synthetic table padding is charged before allocation. See
[the safe HTML contract](../docs/FLOW_SAFE_HTML.md).

Images inside headings and table cells, and images mixed with prose, participate
in measured line layout. Their aspect ratio is preserved without upscaling,
capped at 1.75 times the font size in height and 36 times the font size in width,
and fitted again to the available lane. A paragraph containing only images and
whitespace retains the full-size figure layout.

Images remain atomic during wrapping and share line height and baseline
placement with styled text and mathematics. Their public reading text contains
the original alt text exactly once; decorative empty alt stays empty. Dimension
completion and reflow use the existing asset generation and display tokens.
Hosts still own authorization and decoding. No resource is fetched by rendering.
See [the inline image contract](../docs/FLOW_INLINE_IMAGES.md).

## Portable projects in the demo

The Canvas workspace provides a separate `.fmdflow.bundle.json` download that
contains the exact source, applied publishing settings, all explicitly selected
images and the embedded-image enable/disable choice. The original source-only
`.fmdflow.json` format and its version-one schema remain unchanged.

Selected images retain their original bytes and logical names. Directory
selections also retain the Markdown file's path within the selected root; a
restored selection can be rebased without reopening the original folder.
Portable projects include unused selected images, and the existing replacement
review shows the total image count and byte size before the document is replaced.
No network access or filesystem handles are restored.

Project save/open is owned by the source editor and works without WASM, Canvas
or a worker. Import validates all metadata, path rules, sizes and canonical
base64 before decoding image buffers. Pending operations are fenced against
source, settings and image-grant changes; cancellation and page suspension
invalidate prepared work. The limits remain 128 images, 8 MiB per image and
32 MiB combined, with a 64 MiB limit on the JSON envelope. See
[the portable project format and lifecycle](demo/FLOW_PORTABLE_PROJECT.md).

## Native Mermaid diagrams

Every `wasm-flow` build renders supported flowcharts, state diagrams, sequence diagrams and pie
charts as native paths with measured bundled-font labels. Dashed and thick
strokes, arrowheads, curves, node shapes and label colors survive the shared
compiler. The complete measured scene fits the available lane and refits after
reflow. It keeps the compiler's light colors on an explicit white backdrop.
Canvas consumes native paths and glyph outlines without browser text shaping,
SVG execution, images or resource fetching.

Path items may now carry an optional `stroke` record with RGBA color, width,
dash lengths/offset, cap, join and miter limit. All seven fields are required
when a stroke exists. With a stroke, `fill: null` means stroke-only and admits
nonempty open subpaths; explicit RGBA fill paints both, with closed contours.
Absent/null stroke retains the existing closed-fill contract. Optional text
`fill` supplies actual native label RGBA; omit it for the semantic palette.
Bounds include conservative stroke extents. Update the consumer alongside the
producer to preserve these additive schema-one capabilities.

The `diagram` reading leaf retains complete code source for supported and
unsupported diagrams. The reader presents a labeled region with literal
`pre`/`code` text, preserving indentation and final-newline selection/Copy.
Unsupported syntax or scene features show a visible fallback reason and source;
ASCII/ditaa keeps the ordinary code-block role. Source/scene limits and active
font coverage still apply, and failed transactions retain the previous state.
See [the complete Flow diagram contract](../docs/FLOW_DIAGRAMS.md) for examples,
the supported syntax, limits and actual native/WASM browser checks.

## Authored soft hyphens and zero-width breaks

Flow interprets U+00AD (soft hyphen) and U+200B (zero-width space) in prose.
Both are invisible when the text fits without a break. A chosen soft-hyphen
boundary paints a real hyphen in the original inline face; a zero-width
boundary adds no glyph. The final line is reshaped and checked against its
available width, including the selected hyphen.

This applies to headings, paragraphs, lists, quotations and table cells,
including styled links and prose beside inline mathematics. Ordinary spaces
remain break opportunities when followed by invisible hints. Inline/fenced
code and literal TeX fallback keep their source characters and existing
shaper behavior. Hints do not enable automatic dictionary hyphenation.

Reading text, source copying and each text fragment's UTF-8/UTF-16 coordinates
retain the authored characters. A painted hyphen belongs to the source soft
hyphen; it does not insert a character into the document. Unused hints share
source ownership with neighboring glyphs. An isolated hint-only styled fragment
has one source cluster, zero glyphs and zero width. Update the Canvas consumer
with the rebuilt WASM package so it accepts this exact source-only form.

Bounded shaping windows count original source bytes, including invisible
controls. A work-window boundary is not itself a line break. Authored hints
can separate an ASCII ligature after final-boundary reshaping; other host
grapheme clusters remain indivisible. Existing shaping, item and line budgets
still apply. The three-argument Rust display-list API preserves literal-code
ownership while retaining its existing unstyled typography.

## Optional horizontal CJK text

Build the native/WASM producer with `cjk-face` to include the existing bundled
Simplified Chinese fallback font in Flow. For a dedicated browser Flow build,
use `--no-default-features --features wasm-flow,cjk-face` when building the
`wasm32-unknown-unknown` library, then generate matching wasm-bindgen bindings.
This is a compile-time capability; there is no JavaScript option that downloads
or activates a missing font. The default lean build keeps its smaller font set
and returns `LAYOUT_ERROR` for CJK text it cannot shape. A failed edit retains
the last successful source, revisions and display.

The enabled profile admits mapped BMP Han, precomposed hiragana/katakana and
horizontal CJK punctuation. Latin text keeps its selected body, emphasis or code
face; each CJK cluster records the actual bundled fallback font ID and measured
advance. Canvas requests that font's real outlines through `glyphOutlines`, with
no browser font selection or network request. The shared layout uses real font
extents for line heights, baselines, wrapping and list-marker placement. CJK
text works in headings, paragraphs, emphasis, links, lists, quotes, table cells,
code and beside inline mathematics. Source editing, fragment UTF-16 selections,
reading search and native Copy retain the original characters; source-byte Copy
also retains a BOM and original CRLF line endings.

The fallback is one regular Simplified Chinese face, including when used inside
bold, italic or code spans. It does not synthesize CJK weights, language-specific
glyph variants or vertical text. Missing glyphs, supplementary Han, Hangul,
decomposed kana/unsupported combining sequences, CJK variation selectors, bidi and
joined emoji still require a suitable host shaper and are refused rather than replaced
with missing-glyph boxes or silently dropped characters.

## Optional monochrome emoji

Build with `--no-default-features --features wasm-flow,emoji-face` to draw mapped
standalone emoji such as `🚀`, `✅`, `📦` and `🎉` with the existing bundled Noto
Emoji outlines. The feature also admits standardized presentation sequences
such as `⚠️` and `©️`: VS16 selects the emoji face, while VS15 requires an actual
glyph in the chosen text/symbol face. A base and its selector share one complete
UTF-8/UTF-16 cluster, so wrapping and hit testing cannot split them. The source
and semantic reader retain both characters when copying or editing.

Emoji works in ordinary styled text, headings, lists, quotes, tables, code and
beside mathematics. Measured font extents determine line height and baseline.
Canvas paints actual glyph paths without downloading images or using a system
emoji font. Add `cjk-face` independently when both repertoires are needed.
The regular monochrome face does not synthesize colored, bold or italic emoji.

The lean profile still refuses uncovered emoji. ZWJ sequences, skin tones,
flags, keycaps, tag sequences, arbitrary presentation selectors and missing
glyphs remain `LAYOUT_ERROR` failures that preserve the previous document.
See [the precise font and source contract](../docs/FLOW_EMOJI_TEXT.md).

## Limits and scope

The JS facade checks a 4 MiB UTF-8 source limit and an 8 MiB individual asset
limit before WASM ingress. Rust additionally bounds source lines, AST nodes,
projection strings, request counts, 32 MiB aggregate assets, and shaping work.
The JavaScript facade rejects shared asset buffers; copy them to owned bytes.

After asynchronous creation, all operations are synchronous. Use a Web Worker
for off-main-thread editing; this API does not silently create one. Edits still
reparse complete bounded snapshots. The bundled adapter is the existing simple
left-to-right profile, not full multilingual/bidirectional shaping. Unsupported
scripts or sequences produce a structured `FlowError` while preserving the
last successful document. Use Rust `FlowSession` with a host shaper for broader
coverage. This entry point exposes drawing data, not a built-in Canvas/GPU UI.

`dispose()` is idempotent and releases the native session and retained cache.
All later operations except checking `disposed` fail with `SESSION_DISPOSED`.
Snapshot mutation in JavaScript cannot modify the Rust session.

## Executable checks

`node --test wasm/flow_session.test.mjs` exercises the JS transport contract with
an explicit test double; it is not proof of the Rust renderer. The separate
`wasm/flow_smoke.mjs` loads the **generated** class and checks rich layout, edits,
stale selections, image reflow, font data and fresh-session equivalence. It is
invoked by both `scripts/check-wasm-package.sh` and the DSR quality route
`scripts/dsr-wasm-package.sh`.
Type declarations are checked with `tsc --noEmit --strict --target ES2022
--module NodeNext --moduleResolution NodeNext wasm/flow_types_test.mts`.

`tests/flow_discretionary_breaks.rs` asserts actual bundled glyphs, authored
breaks, source/caret coverage, literal-code ownership, and bounded table/text
layout. `node --test wasm/flow_canvas_break_hints.test.mjs` checks source-only
fragment admission, malformed payloads, work limits and cancellation using
explicit Canvas/session fixtures; it does not execute the WASM renderer.

`tests/flow_cjk.rs` checks the optional font's actual cmap, outlines, advances,
metrics, source/caret ranges, wrapping and bounded-layout continuation, with a
separate feature-off refusal test. Set `FMD_FLOW_CJK_FIXTURE` to emit unchanged
native browser pages for `wasm/tests/run_flow_cjk.py`. That Chromium gate accepts
actual enabled and lean-off generated packages and an actual pre-change package
for ordinary Latin pixel comparison. It checks native/WASM geometry and text,
real CJK ink, exact selection/source bytes, edits/reflow, safe links and refused
unsupported sequences without a substitute renderer or browser shaping engine.

`tests/flow_diagram.rs` exports an actual native fixture when
`FMD_FLOW_DIAGRAM_FIXTURE` is set. The
`wasm/tests/flow_diagram.browser.mjs` suite runs through
`wasm/tests/run_flow_generated.mjs` against matching generated bindings and real
Chromium. It checks native/WASM scene and pixel parity, actual strokes and
dashes, bundled label outlines, exact source Copy, fallback and edit/reflow
transactions. It refuses browser text shaping and resource fetching; see
[reproduction commands](../docs/FLOW_DIAGRAMS.md#executable-checks).
