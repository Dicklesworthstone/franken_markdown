# Measured flow to Canvas

`./flow-canvas` draws exact glyph outlines for the flow engine's measured glyph
IDs, or a compatible `CanvasFlowSession` provider. Bundled Flow sessions use the
existing Rust TrueType outline decoder; providers may also supply cubic paths.
It does not use `fillText`, `measureText`, browser
font selection, another Markdown parser, or another shaping engine. Kerning,
ligatures, source clusters, inline styles, and fallback font identities come
from the existing display list. Both `./flow` and `./flow-worker` expose the
same `glyphOutlines(fontId, glyphIds)` contract; the worker form is asynchronous.

Display and inline mathematics arrive as actual filled vector contours from the
shared `fmd_math` engine. Fractions, roots, large operators, matrices and explicit
formula colors use that geometry directly. There is no browser math parser,
font substitution, SVG image decoding or network dependency in this path.

Rebuild the matching generated WASM package before using this API. An older
binary without `glyphOutlinesJson` is rejected, not silently approximated.

```js
import { createWorkerFlowSession } from "@franken-suite/franken-markdown/flow-worker";
import { FlowCanvasRenderer } from "@franken-suite/franken-markdown/flow-canvas";

const editor = await createWorkerFlowSession(
  "# Guide\n\n**Bold**, *italic*, `code`, and [a link](#guide).",
  { viewportWidth: 640 }
);
const canvas = document.querySelector("canvas");
canvas.style.width = "640px";
canvas.style.height = "480px";
const painter = new FlowCanvasRenderer(canvas);
try {
  const frame = await painter.render(editor, {
    width: 640, height: 480, scrollY: 0, pixelRatio: devicePixelRatio,
    token: editor.token
  });
  // Pointer coordinates are logical viewport pixels, not device pixels.
  const box = canvas.getBoundingClientRect();
  const localX = (pointer.clientX - box.left) * frame.width / box.width;
  const localY = (pointer.clientY - box.top) * frame.height / box.height;
  const hit = await painter.hitTest(localX, localY);
  // The application decides whether/how to activate hit.linkTarget.
} finally {
  painter.dispose(); // clears pixels and paths; does not own the editor
  editor.dispose(); // terminates the worker and its native session
}
```

The example's pointer variables belong in a pointer event handler. The renderer
never installs global listeners or changes CSS dimensions. HTMLCanvasElement
and OffscreenCanvas are supported. `canvasFactory(width, height)` can supply a
fresh staging surface; it must not return the target or a previously painted
surface. This is a presentation backend, not a complete editor widget.

## Geometry and text fidelity

Font outlines are M/L/Q/C/Z contours in baseline-relative, y-up font design units
with nonzero winding. Glyph positions use the display run's cluster geometry,
advances and offsets, never an outline's nominal advance. Every actual glyph
font ID is resolved independently, so a fallback face cannot be drawn with the
primary face's metrics. No fonts are installed in the DOM.

The cubic tuple is `["C", c1x, c1y, c2x, c2y, x, y]`: both control points
and the endpoint are retained exactly and drawn with `bezierCurveTo`.
Quadratic tuples continue to use `quadraticCurveTo`. Every coordinate must
be an explicitly present, finite number with absolute value at most
100,000,000. Filled contours must begin with M and close with Z. Empty glyphs,
multiple contours, requested order and duplicate glyph IDs remain supported.

Cubic support extends both supported outline-provider contracts. The native
`bundled-simple-ltr` profile continues to require bundled font origins and LTR
runs. The native `createFlowSession` and
`createWorkerFlowSession` constructors select their existing bundled faces;
they do not acquire a caller-font constructor through this protocol extension.
Providers own the association between immutable font IDs, metrics and exact
glyphs. Previously supported quadratic batches retain their format.

### Host-positioned horizontal providers

`HOST_POSITIONED_HORIZONTAL_PROFILE` is the exported literal
`"host-positioned-horizontal-v1"`. A `CanvasFlowSession` provider may declare it
on every snapshot or indexed viewport page to paint already positioned LTR and
RTL text. This connects native `BidiLine`/`OwnedTextRun` output and captured host
layout to the same Canvas backend. It requires no generated WASM package when
the host supplies those snapshots and outlines itself.

The provider owns shaping, wrapping, bidi resolution, source provenance and hit
testing. Canvas consumes its immutable geometry. Each text item must have a
finite `baselineY` inside its bounds, a complete `fontRun`, and a width matching
`totalAdvance`. Glyph advances must be horizontal and nonnegative; marks may
have zero advance and retain signed x/y offsets. Both `"bundled"` and `"system"`
font origins are accepted only through this explicit profile. A system origin
means an already captured face with exact provider-owned outlines and metrics;
it does not request browser font selection or promise cross-platform shaping.

Glyphs remain in visual paint order. Clusters remain in logical source order,
with contiguous UTF-8 and UTF-16 coverage of `item.text`. Their glyph ranges and
horizontal intervals must follow the declared `"ltr"` or `"rtl"` direction.
Canvas validates surrogate boundaries and UTF-8 byte counts, then uses the
existing glyph indices and positions without reversing them. For example, an
RTL run for `بَب` can retain these two logical clusters:

| Logical cluster | UTF-8 bytes | UTF-16 units | Visual glyph indices | Horizontal interval |
| --- | --- | --- | --- | --- |
| `بَ` | `[0, 4)` | `[0, 2)` | `[1, 3)` | `[5, 10]` |
| `ب` | `[4, 6)` | `[2, 3)` | `[0, 1)` | `[0, 5]` |

For a mixed-direction `BidiLine`, emit one text item per visual run at its native
`origin_x`. Keep run-local source coordinates in `fontRun`; retain original
source spans and the provider's line-level hit/selection API separately. A
logical selection may have several visual rectangles. Pass those rectangles
unchanged to `render(..., { selection })`; `hitTest` forwards document coordinates
and the displayed token to the provider. Canvas never converts a cluster-local
offset into a Markdown position.

The public `HostPositionedCanvasSnapshot`, `HostPositionedCanvasViewportPage`
and `HostPositionedCanvasTextItem` types describe the required shapes. Supply
the same provider methods used by a native session:

```js
import {
  FlowCanvasRenderer, HOST_POSITIONED_HORIZONTAL_PROFILE,
} from "@franken-suite/franken-markdown/flow-canvas";

// host owns an immutable layout snapshot, exact font inventory and hit service.
const provider = {
  get disposed() { return host.disposed; },
  get token() { return host.token; },
  get layoutOptions() { return host.layoutOptions; },
  snapshot(query) {
    return host.readSnapshot(query); // shapingProfile must equal the exported literal
  },
  glyphOutlines(fontId, glyphIds) { return host.readOutlines(fontId, glyphIds); },
  hitTest(x, y, token) { return host.hitTest(x, y, token); },
};
const painter = new FlowCanvasRenderer(canvas);
const frame = await painter.render(provider, { width: 640, height: 480 });
console.assert(frame.shapingProfile === HOST_POSITIONED_HORIZONTAL_PROFILE);
```

Methods may return promises, including requests to a host-owned worker. For
indexed reads, also supply `supportsViewport: true` and `viewport(query)` with
the existing sparse cursor, exact query echo, effective clips and visit counts.
Every page in one paint must declare the same profile. The bundled native
direct/worker viewport facades continue to admit only their bundled profile;
host transport is supplied independently through `CanvasFlowSession`.

Host font IDs identify immutable captured faces within one provider object.
The renderer isolates that provider's outline/metric cache from other providers
and bundled sessions; switching owners clears the bounded cache. Reuse a provider
object to retain warm paths, and assign a new font ID whenever captured font data
changes. The cache uses weak provider keys and retains no source through them.
Unknown profiles, malformed source/cluster geometry, missing baselines and
unsupported vertical advances fail before publication. Existing revision fences,
selection ownership, staging, cancellation and path/glyph budgets still apply.

Host text admission additionally limits visible-Y text to 1,048,576 UTF-16 units
per frame, lowered with `limits.maxSourceTextUnits`. Source scanning cooperates
with the existing work scheduler. Array membership and scalar metadata are
captured before yielding; later objects are validated when read, while admitted
coordinates and source ranges cannot be changed by a provider during a yield.

Direct facades and worker servers validate outlines before returning them.
Worker clients also check the returned font identity, glyph IDs and complete
path grammar against the captured request. Malformed provider responses and
mismatched worker replies terminate that worker session; a typed request
refusal such as `UNKNOWN_FONT` retains the existing recoverable behavior.

Authored prose break hints retain source coordinates even when they paint no
glyph. A hint-only fragment is admitted only when its complete nonempty text
consists of U+00AD/U+200B, it owns exactly one cluster with exact UTF-8/UTF-16
ranges, and its glyph range, advance and width are all zero. Canvas requests
the actual face's metrics without inventing a glyph. Normal glyph-bearing
clusters retain their existing validation.

Source-only validation has a separate ceiling of 65,536 UTF-16 units per frame
and yields cooperatively during long scans. These units do not consume the
visible-glyph budget. Invalid source ranges or an exhausted budget reject the
attempt before publication and preserve the last complete frame.

Mixed text/math lines carry an explicit `baselineY` measured by native layout
from the actual bundled font metrics and formula extents. Canvas uses that
absolute logical coordinate, then applies each glyph's existing vertical offset.
Tall fractions and radicals expand their line box; adjacent prose, formula paths,
links and decorations retain the same native layout. A supplied baseline must
be finite and lie within the line bounds, allowing only native f32 edge-rounding
error. Invalid placement rejects the paint before publication.

For bundled pages, when `baselineY` is absent or null, Canvas preserves the existing presentation
policy: fragments sharing the same line top and height share a baseline derived
from the largest actual-face ascent and descent, with remaining leading split
above and below. Fragments across snapshot-page boundaries share that baseline.
Changing the horizontal scroll offset does not change either baseline policy.
Rasterization quality and pixel antialiasing remain browser/platform dependent;
this is not a claim of identical pixels across all operating systems.

The target's backing store is the viewport only, not the entire document. The
renderer reads 256-item pages under one captured source/layout token, retains
visible-Y drawing items, and applies scroll and explicit device-pixel transforms.
When `session.supportsViewport === true`, it uses the existing native spatial
index through `viewport({ viewport, afterIndex, limit: 256, glyphs: true, token })`.
Offscreen drawing pages are not serialized or transferred to JavaScript. The
native index is built lazily once per display list, invalidated by edits/reflow,
and can still visit many entries for heavily overlapping geometry. There is no
constant-time scrolling claim and no duplicate JavaScript document index.

Spatial pages retain original item IDs and include effective clips for omitted
ancestors. Their text-line context includes horizontally offscreen and fully
clipped text at visible Y, preserving shared baselines across pages and horizontal
scrolls. The f32 query rectangle rounds outward; actual ink and hit testing retain
the original logical viewport. All pages must agree on token, total inventory,
bounds and query. A sparse cursor is never interpreted as a visible-item count.

Older/custom sessions that do not advertise viewport support keep the bounded
full-snapshot path. An advertised but missing/failing viewport implementation is
an error, never a silent full-scan retry. No new option or opt-in is needed in
the existing live preview. To change wrapping, call/await `editor.reflow(...)`
first; changing paint width alone only changes the viewport.

Clipping covers exactly the declared number of subsequent primitives and
survives page boundaries, including nested clips. Tables, blockquote accents,
checkboxes, rules, and strikethrough decorations are drawn. Heading/link anchors
are interaction data, not ink. Diagram primitives with only classification and
bounds are refused rather than rendered as invented path geometry. The backend
currently accepts the bundled simple-LTR profile, not RTL or vertical text.

## Mathematics and filled paths

Matching native producers emit `kind: "path"` items for display and inline math. Their
`commands` are closed M/L/Q/C/Z contours in absolute logical display coordinates
(downward-positive y), filled with nonzero winding. Endpoints and every Bézier
control point must fit `bounds`, allowing only native f32 edge-rounding error.
`fill: null` uses `colorRole` from the host palette; a four-channel RGBA tuple in
0..1 supplies an explicit formula color and overrides that role. Paint order
preserves overlapping glyphs, rules, drawn radicals and nested color changes.

Each item contains at most 65,536 commands; the native display and browser's
visible filled-path inventory are capped at 262,144. Filled paths also share the
existing per-frame retention and execution budgets with text glyph outlines.
They are copied and validated before a yield, then drawn cooperatively in the
same private staging surface. They never enter the font cache or request a font,
image, external resource or browser text measurement.

Math needs the matching native/WASM producer and this Canvas consumer.
The new primitive extends schema 1; older consumers reject it as unsupported.
Older generated packages that still emit literal formula text do not gain
typesetting merely by updating the JavaScript. Inline formulas are atomic line
content, with real math-engine text/display styles and measured baselines; they
may wrap between surrounding text and a formula, never through formula paths.
Unsupported or bounded-out formulas retain their complete TeX through the native
producer rather than disappearing. Inline fallback text items expose a nonempty
`mathFallback` reason of at most 160 Unicode scalar values. The consumer validates
that diagnostic before drawing; hosts can inspect it in the ordinary snapshot.

The separate reading surface uses a `math` leaf for block formulas and `math`
annotations on inline reading ranges. Both retain exact TeX, so formulas remain
searchable and selectable, including a range across surrounding styled prose.
A path's enclosing source span supports source navigation; it does not invent
a glyph caret or TeX-to-symbol selection map. See `READER.md`.

## Atomic preparation and cancellation

All pages, paths and optional images are prepared before a fresh staging surface
is drawn. Only after a final revision check is that surface copied to the target.
Invalid data, stale responses, budget exhaustion, and asynchronous image/outline
failures leave the last successfully published frame and pixels intact. A browser
allocation or final target-blit failure cannot be rolled back; its frame token is
invalidated rather than falsely identifying partially updated pixels as valid.

A newer paint supersedes an older pending paint. An AbortSignal cancels waiting
promptly, but is deliberately NOT forwarded to the worker operation: canceling
an in-flight worker request would destroy the editing session. Late replies are
observed and discarded, not published and not leaked as unhandled rejections.
The method's returned frame identifies precisely the painted source and layout.
`hitTest` maps local logical coordinates using that frame and rejects stale
geometry. Call `clear()` immediately to stop presenting revoked resources;
re-render failure must not be treated as authorization to keep showing them.

## Cooperative rendering

Expensive JavaScript paints now yield to real event-loop turns, rather than
only chaining already-resolved Promises. This lets input events, cancellation,
source changes and newer paints interrupt synchronous snapshot scans, large
text-fragment preparation, baseline work and warm-cache drawing. Small paints
stay on the no-timer fast path; no new option or scheduler dependency is needed.

A shared work counter requests a zero-delay timer around every 4,096 logical
work units. Glyph preparation and contour execution checkpoint in 128-unit
chunks, including inside a single large cached outline. Empty outlines and
vector/selection work also count. This is cooperative scheduling, not a hard
millisecond deadline: native calls, JSON parsing, individual Canvas operations,
and already-bounded wire validation/copying remain synchronous. In particular,
outline and filled-path validation and immutable copying stay in the same turn
(at most 65,536 commands per wire batch/item) so a provider cannot mutate admitted data during a
suspended copy. Worker RPC cancellation is still never used for paint aborts.

Only the private staging surface is drawn during these slices. Every resumed
slice rechecks cancellation, disposal and source/layout identity. A superseded,
revoked or stale stage is discarded; it cannot publish partially drawn paths
or later resurrect pixels after `clear()`/`dispose()`. The final token check and
target blit remain in one uninterrupted turn. Font caches retain only admitted
immutable paths, independent of whether the paint eventually completes.

## Explicit image and accessibility ownership

Pending or unresolved images get a geometric placeholder. For resolved image
descriptors, `resolveImage(info, token)` may return an already-authorized decoded
CanvasImageSource, asynchronously if needed. No URL is fetched and no asset bytes
are decoded automatically. The host validates destination, credentials, resource
limits and decoded content before supplying it. The renderer does not cache image
resources or call `close()` on caller-owned ImageBitmaps. A cross-origin image can
taint the canvas under normal browser rules; resource/CORS policy stays with the
host. Make any cache key include the document/resource authorization context.

For a ready-to-use bounded PNG/JPEG ownership pipeline, use `./flow-assets`
with an explicit host loading callback; see `ASSETS.md`. It feeds actual image
dimensions back into layout and lends authorized bitmaps through `resolveImage`.
The Canvas renderer itself still never fetches or decodes an image implicitly.

A `selection: { revision, layoutRevision, rectangles }` overlay must match the
painted layout. Rectangles are painted behind text, not converted into guessed
source ranges. Text copying remains a separate session selection operation.
Canvas pixels are not an accessibility tree. Use the session's `readingOrder`
pages to build a host accessibility/semantic surface; use its text-selection API
for logical copying. This backend does not advertise native DOM text selection
or install keyboard navigation on its own.

## Resource bounds

The default pixel cap is 16,777,216 per surface (target and staging coexist).
Logical dimensions are at most 16,384; device-pixel ratio is explicitly supplied
in (0, 8], with each resulting pixel dimension also at most 16,384. Default work
caps are 500,000 scanned items, 10,000 retained visible-Y items, 50,000 glyphs,
1,048,576 distinct per-frame path commands and 2,000,000 executed commands.

For indexed paints, `maxScannedItems` charges the sum of native `visitedEntries`
across pages, rather than rejecting a large document for its offscreen inventory.
Legacy paints still admit/scan the complete inventory under that same limit.
Frames expose `queryMode`, `totalItems`, `scannedItems` and `receivedItems` to
separate full document size, native candidate visits and transferred primitives.
Native visits exclude initial index construction and tree traversal overhead;
these counts are not timing benchmarks or a bound on native index-build work.

The LRU outline cache retains at most 2,048 glyphs and 262,144 path commands;
font metrics have a separate 32-entry cap. Cached paths contain no source spans,
absolute coordinates, document content, link targets or image authorizations.
Consumers can lower every exposed limit, including disabling cache retention.
These are structural/work limits, not exact browser/GPU allocation accounting.
The Rust decoder also limits batch size to 256, decoded commands to 65,536 and
JSON output to 16 MiB. Empty glyph batches return font metrics only.

Filled display paths retain absolute document coordinates only for the current
paint. Their 262,144-command aggregate ceiling is independent of the glyph LRU;
both count toward `maxFrameCommands`, and both count toward `maxDrawCommands`.

## Tests

`node --test wasm/flow_outlines.test.mjs` checks the native-wire boundary and a
real worker round trip over an explicitly synthetic native provider. It covers
exact cubic controls, mixed quadratic/cubic batches, every coordinate position,
the command ceiling, and altered replies at both sides of the worker boundary.

`node --test wasm/flow_canvas_cubic.test.mjs` checks cubic provider geometry
through both snapshot and viewport reads, baseline/offset transforms, nonzero
contour fill, immutable caching, command budgets and failed-paint preservation.
Its control coordinates come from the independent Source Sans 3 O reference in
`tests/svg_cff_fonts_test.rs`; display runs, metrics and the recording Canvas
are test fixtures. It proves consumer behavior, not native CFF decoding.

`node --test wasm/flow_canvas_positioned.test.mjs` checks the explicit provider
profile, RTL mark placement, exact UTF-8/UTF-16 coverage, captured system origins,
cache isolation, limits and cancellation. Its native providers and recording
surfaces are fixtures. The actual native producer/replay is a separate required
invocation, never a missing-artifact skip:

```sh
cargo run -p fmd-font --no-default-features --example flow_canvas_provider > /tmp/flow-bidi.json
node wasm/flow_canvas_positioned_smoke.mjs /tmp/flow-bidi.json
```

The replay consumes real `BidiLine` output and decoded outlines for the original
test face, with independent HarfBuzz glyph/placement expectations. It exercises
both paragraph directions, dense/indexed pages, direct and actual worker
transport, disjoint native selections and exact hit forwarding. The recording
Canvas proves consumer geometry and publication, not browser pixels or automatic
Arabic support in bundled Markdown Flow.

`python wasm/tests/run_flow_canvas.py --chromium /path/to/chromium` uses installed
Python Playwright and Chromium to exercise the production Canvas renderer with
actual pixel assertions. It loads local module bytes as Blob modules, without a
server or network. The glyph fixtures are synthetic: these checks prove Canvas
geometry, paths, baselines, clips and publication behavior, not Rust decoding.
The HTML entry `wasm/tests/flow_canvas.browser.html` runs the same suite when the
repository is served normally. No browser dependency is added to the renderer.

`wasm/flow_outlines_smoke.mjs` instead loads a real generated WASM package,
requests paths for actual shaped glyphs and compares synchronous and worker
responses. Both package assembly gates invoke it. This test must execute before
claiming end-to-end generated-WASM proof; source checks are not a substitute.

Types: `tsc --noEmit --strict --target ES2022 --module NodeNext
--moduleResolution NodeNext wasm/flow_canvas_types_test.mts`.

`node --test wasm/flow_canvas_math.test.mjs wasm/flow_reading_math.test.mjs`
checks path grammar, control hulls, RGBA, shared budgets, immutable ownership,
worker delta preservation, cancellation and literal formula semantics.
`tests/flow_math_display.rs` can emit actual native snapshot/viewport/reading
payloads when `FMD_FLOW_MATH_FIXTURE=/path/to/math.json` is explicitly supplied.
Pass that file to `python wasm/tests/run_flow_math.py --fixture /path/to/math.json
--chromium /path/to/chromium` for real Canvas and selectable DOM assertions.
The browser gate consumes native geometry unchanged; it is native-wire/browser
evidence, separate from a generated-WASM execution claim.

To also execute real generated bindings, add `--generated-package /path/to/web-bindings`
with matching `franken_markdown.js` and `franken_markdown_bg.wasm`. That optional
mode initializes the public `createFlowSession` facade from supplied WASM bytes,
compares real snapshot/viewport/reading output with the native fixture, and
exercises source replacement, edits, reflow, visible fallback and stale paints.
Formula-only paints must make no text-outline, font-byte, image or asset requests;
all browser network requests remain blocked and reported. The report records
the generated glue/WASM hashes separately from native-wire fixture evidence.

## Live editing example

Serve the assembled package and open `demo/flow-canvas.html`. It connects the
production worker session, outline API and Canvas backend: source edits are
coalesced, resizing changes measured wrapping, and scrolling repaints only a
viewport-sized surface. Matching packages use indexed viewport pages; legacy
packages retain the bounded full scan described above. A selectable reading-text panel provides a logical-text counterpart,
not a claimed full accessibility widget. Link clicks report targets rather than
navigating. Images remain placeholders until the user explicitly selects local
files. The picker, reference insertion and revocation controls use `./flow-assets`;
no image URLs are fetched and no files are uploaded. Text paints before image I/O,
and completed images trigger a coalesced refresh. See `ASSETS.md` for limits and
ownership. Your textarea remains authoritative after a refused edit or worker
loss. Restart is explicit, with no automatic replay of uncertain mutations.

`node --test wasm/tests/flow_preview_controller.test.mjs` executes eight
controller tests using explicit session/painter doubles, separate from the
Chromium pixel and generated-WASM tests. The demo itself needs the matching
built `pkg/` and a server allowing module workers; it does not install a fallback
renderer when that artifact is missing.

## Indexed rendering regressions

`node --test wasm/flow_canvas_viewport.test.mjs` checks the production renderer
and actual direct/outline facades with explicit native-wire and 2D recording
doubles. It includes sparse pagination, a million-item inventory without prefix
reads, nested clips, cross-page baselines, f32 coverage, work budgets, legacy
negotiation, image ownership, cancellation and 30 seeded mixed-scene comparisons
against the dense path. These prove JS behavior, not native performance or a
built WASM artifact. Native spatial-index tests remain a separate build gate.

## Cooperative and browser regressions

`node --test wasm/flow_canvas_viewport.test.mjs wasm/flow_canvas_cooperative.test.mjs`
includes real event-loop timers, a 50,000-glyph fragment, a single 65,536-command
warm cached contour, empty-outline glyphs, vector-only work, reflow/edit races,
replacement paints and disposal. The recording surfaces remain explicit doubles.

`python wasm/tests/run_flow_canvas_viewport.py --chromium /path/to/chromium`
uses actual Chromium Canvas pixels and event scheduling. It compares indexed
and dense output across scroll/pixel-ratio combinations, nested clips, images,
selection and cross-page mixed-face baselines. DOM input aborts a partially
staged cached contour while prior target pixels remain intact; a replacement
paint wins without late pixel resurrection. Modules are loaded from local bytes,
without a server or network. Native sessions and font contours are synthetic;
this does not claim Rust decoding or a generated-WASM build.
