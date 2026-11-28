# Revision-bound HTML and PDF export

Flow sessions export complete documents through the existing HTML/PDF renderer.
The input is the session's original Markdown, its bundled font preset and its
host-authorized encoded image payloads. No Canvas screenshot, DOM-to-PDF library,
second JavaScript parser, remote asset fetch or browser print dialog is involved.

```js
import { createWorkerFlowSession } from "@franken-suite/franken-markdown/flow-worker";

const session = await createWorkerFlowSession("# Report\n\nOriginal **Markdown**.");
try {
  const document = await session.exportDocument("pdf", {
    title: "Report", pageNumbers: true, metadataEpochSeconds: 0
  }, session.token);
  const blob = new Blob([document.bytes], { type: document.mimeType });
  // The host owns presenting/saving this Blob and releasing any object URL.
  // Inspect document.diagnostics before treating a render as publication-ready.
} finally {
  session.dispose();
}
```

For multi-format publication, use `exportDocuments(requests, token)`. Formats
must be unique and the batch contains one to four requests. The session validates
the complete request before rendering, captures source and retained image assets
once, then renders in caller order. A source/layout change or failure in any
renderer rejects the whole operation; no partial result array is published.
Synchronous sessions hold their one export slot for the complete batch.

Worker sessions expose the same method when `supportsExportBatches` is true.
The whole publication is one queued RPC, so edits cannot interleave between
formats and one abort/deadline governs the complete batch. Older workers fail
explicitly rather than decomposing the request into separately observable
exports. Individual outputs keep their own `maxOutputBytes` cap, while combined
returned bytes are capped at 128 MiB. Each rendered output must fit the remaining
combined budget before the session copies and retains it. Overflow, an empty
output, or an exhausted budget stops the batch before any later renderer starts;
the entire publication is rejected. A budget refusal leaves the session usable.
Renderer temporary memory is outside this output budget.

The same `exportDocument(format, options, token)` method exists on synchronous
sessions, but it returns a Promise. That Promise does NOT make synchronous WASM
execution nonblocking: use a worker session for UI applications. Worker exports
are serialized with edits, reflow and asset delivery. A request queued behind an
edit keeps its original token and fails stale rather than changing the requested
source. The returned data-only record includes the source/layout token, format,
MIME type, owned bytes, original source byte length, asset counts and diagnostics.

## Fidelity and options

All four formats accept an export-only `appearance` preset: `"auto"`, `"light"`,
`"dark"`, `"charcoal"`, `"high-contrast-light"` or `"high-contrast-dark"`.
Fixed selections override the viewer's automatic dark mode. Auto keeps the
existing policy (deterministic light for PDF/SVG); omission preserves legacy
output. This changes the native publication without changing Canvas colors,
the source/layout token, or session typography. Each target in a publication
may select its own palette. The adapter captures the option before rendering
or worker queueing and checks `result.appearance` against that captured value.
Explicit selection, including auto, requires matching rebuilt WASM and worker
packages; missing or conflicting acknowledgments fail with
`UNSUPPORTED_WASM_PACKAGE`. The same option and receipt apply to `verifyPdf`.

Every publication inherits the session's immutable authoring `profile`, when
selected at creation. HTML, PDF, EPUB and SVG all receive that same grammar;
single and batch results report it as `result.profile`. Preview and publication
cannot choose different dialects through an export option. Omission retains the
existing extended grammar and legacy renderer argument shape. A requested
profile that the packaged renderer cannot honor is an explicit
`UNSUPPORTED_WASM_PACKAGE` failure.

This is document export, not pixel parity with the live flow layout. It uses the
shared document renderer's paragraph, page, table and typography implementation.
The session's `sans`/`serif` preset is retained; viewport width and Canvas pixel
sizes are not converted into invented PDF page geometry. PDF metadata defaults
to epoch zero for repeatable bytes; supply a nonnegative safe integer timestamp
to use another date. Raw HTML is always escaped on this entry point. Font
injection, ambient image loading and arbitrary renderer settings are not
accepted. Use the separately documented general render API for other policies.

Both formats accept title, language, TOC/depth and a lowered `maxOutputBytes`.
HTML also accepts dark mode and `htmlFontFormat: "woff1" | "woff2" | "ttf"`
for embedded font subsets; omission keeps WOFF1. HTML and EPUB accept a
replacement `customCss` string of at most 4 MiB of valid UTF-8. The text is
captured before asynchronous rendering or worker queueing, preserving whitespace;
an explicit empty string disables the default stylesheet. Omission keeps the
default styling. This applies to single exports and multi-format publications.
PDF and SVG reject stylesheet overrides. Worker queue byte limits include CSS.
The HTML renderer protects the enclosing style element, but CSS otherwise
remains host-supplied content: use self-contained styles for offline documents.
The render core never fetches stylesheet URLs.

PDF accepts author, page/line
numbers, body/table sizes, heading scale, a page target and
`microtype: "disabled" | "protrusion" | "expansion"`. Expansion enables glyph
expansion without protrusion; protrusion keeps the conservative combined mode.
Unknown,
wrong-format and coerced settings are errors, not silently ignored preferences.
The TypeScript declarations expose format-specific option types.

PDF accepts `typography: { homogeneous?, antiriver?, pareto? }` with boolean
switches for the existing native line-breaking refinements, plus the boolean
`optimalPagination` to select global page breaking. All are opt-in. The nested
record is deeply copied and frozen before asynchronous export or worker
queueing; caller mutations cannot retarget queued output. Worker admission
counts the record and its booleans along with other export inputs. HTML rejects
these PDF settings, and EPUB/SVG do not accept HTML font-container selection.
These options work in both single exports and `exportDocuments()` publications.

```js
const pdf = await session.exportDocument("pdf", {
  typography: { homogeneous: true, antiriver: true, pareto: true },
  optimalPagination: true, microtype: "expansion",
}, session.token);
const html = await session.exportDocument("html", {
  htmlFontFormat: "woff2",
  customCss: ".fmd { max-width: 60rem; margin: auto; line-height: 1.7; }",
}, session.token);
```

The general renderer checks the generated binding's positional signature before
sending a requested typography or font-format option. An older package fails
with `UNSUPPORTED_WASM_PACKAGE` and a rebuild explanation, preserving ordinary
exports rather than silently losing the requested setting.

PDF also accepts native running bands, including a repeated logo. Supply image
bytes explicitly through `pdfImages` when the logo does not occur in Markdown:

```js
const publication = await session.exportDocument("pdf", {
  pdfImages: [{ destination: "brand.svg", bytes: logoBytes }],
  running: {
    header: { image: { dest: "brand.svg", position: "right", heightPt: 24 }, left: "{title}" },
    footer: { center: "{page} / {pages}" },
  },
}, session.token);
```

`image.dest` names a supplied asset after trimming surrounding whitespace from
both destination keys. Position is `left` by default, or
`right`; height is an optional positive integer in points (at most 65535).
Omitting height lets the native renderer fit the margin. Native image decoding,
aspect ratio, text clearance and margin-fit errors apply. A fitted image must be
at least 0.01 pt in both dimensions; a smaller result fails with
`pdf_running_image_invalid`. Increase the height, available page width or margin,
or use artwork with a less extreme aspect ratio. A logo requires a matching
rebuilt package with the additive running-image binding.

Running templates allow at most 4096 UTF-8 bytes per slot, matching the native
binding, and 16384 UTF-16 units across all slots. Malformed Unicode and over-limit
templates reject before reading the session or dispatching work to a worker.

These explicit images are export inputs and do not change Markdown, the live
preview, session asset grants or the source/layout token. Exact non-shared
`Uint8Array` views are deeply copied before enqueueing. Admission allows at most
1,024 entries, 8 MiB per image, 32 MiB total supplied bytes and 64 KiB of UTF-8
destination bytes, both per key and in aggregate. The merged session/explicit inventory shares the existing
export count, unique-byte, destination and copy/comparison bounds. Trimmed keys
with equal bytes deduplicate; conflicting payloads fail
`AMBIGUOUS_EXPORT_ASSET`. Worker queue byte limits apply as usual. This option
is PDF-only and cannot bypass unresolved source-image checks.

## Image authority and completeness

Every source image must be resolved AND have encoded bytes retained in the native
session by `provideAsset({ ..., bytes })`. Export reads the complete native asset
inventory, including images in headings and table cells that the editor may show
only as text. Visible display snapshots are not used to prove that all source
images were collected. A dimensions-only Canvas bitmap is not
an exportable asset. Missing bytes fail with `UNRESOLVED_EXPORT_ASSET`; exports do
not fetch, invent placeholders or silently omit that image. After a source edit
or asset reload, authorize and supply the new generation before exporting again.
The existing `reuseAssets` option remains an explicit host attestation, not an
automatic export optimization.

Source-carried `data:` images use the same authority and completeness checks.
Hosts may explicitly resolve them with `loadEmbeddedFlowImage` from `./flow-assets`
and retain their decoded original bytes. A host refusal remains unresolved; an
explicit replacement payload takes precedence over the bytes in the source URL.
The 64 KiB UTF-8 destination bound is shared with preview and the bounded
HTML/PDF/EPUB/SVG publication path. Encoded URL expansion counts toward the
destination budget; image bytes have their own existing limits. See `ASSETS.md`
for supported headers, percent/base64 decoding and revocation controls.

Complete collection requires the matching generated WASM package with
`FmdFlowSession.assetInventoryJson`. Older artifacts continue to support editing,
but document and batch exports return `UNSUPPORTED_WASM_PACKAGE` with rebuild
guidance. They cannot silently fall back to scanning only painted images.
Inventory pages carry both source and layout revisions; inconsistent or partial
pages, duplicate request IDs and malformed image records reject before rendering.
The worker uses this same private inventory reader inside its local session, so
all formats and an entire export batch share the same completeness checks.

Assets are addressed by exact Markdown destination in the shared renderer. Equal
payloads for repeated destinations are deduplicated. Different payloads for the
same destination fail with `AMBIGUOUS_EXPORT_ASSET`, since the renderer cannot
represent that occurrence-specific distinction honestly. The native renderer's
image-format capabilities and diagnostics still apply; successful admission of
bytes does not certify that they decode or that the exported document is perfect.
Opening an exported HTML document is a separate host action, not sandboxed viewing.

## Lifecycle and bounds

The adapter captures and owns all input before awaiting the renderer, then checks
the token again before publishing output. A concurrent edit/reflow, asset change
or disposal makes the delayed result unusable. It retains one physical export
slot per session; another direct call fails `EXPORT_BUSY` until that slot settles.
Worker queue admission, deadlines and cancellation use the existing RPC rules:
queued cancellation removes the request, while in-flight cancellation terminates
the owned worker and loses the session. Never assume rollback or automatic replay;
retain authoritative Markdown in the host and restart explicitly when necessary.

Limits are 4 MiB source (existing flow admission), 1,024 image occurrences, 8 MiB per image, 32 MiB total unique image payloads and
64 Ki UTF-16 destination units. Total image bytes inspected, including duplicate
occurrences, are separately capped at 64 MiB to bound copy/comparison work. Result diagnostics are bounded to 1,024 entries
and 64 Ki UTF-16 message units. Published output defaults to 64 MiB and may be
limited further per call. These limits bound export admission/copying/publication,
NOT every temporary allocation, native render duration or the whole WASM heap.
The output cap is checked after native rendering and before worker transfer.

## Verification

```sh
node --test wasm/flow_asset_inventory.test.mjs wasm/flow_export.test.mjs wasm/flow_export_worker.test.mjs
tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext wasm/flow_export_types_test.mts
scripts/check-wasm-package.sh export
```

The Node tests execute the actual adapter/protocol/transport, including real Node
worker threads and transfer lists, with explicitly identified native-core doubles.
The package gate separately runs `flow_export_smoke.mjs` against generated WASM:
it compares synchronous and worker HTML/PDF bytes with the general render API,
including real PNG embedding, source edits, stale tokens and diagnostics. A test
of doubles is not a substitute for that generated-artifact gate.

## Live editor and image payload retention

`demo/flow-canvas.html` now has **Prepare HTML**, **Prepare PDF**, and a separate
**Download** link. Preparing a document does not save or open it automatically.
The controller requires the actual textarea source to match the successfully
applied source and displayed revision, and refuses an active image batch. Source
edits, session restart, changed image authorization, new geometry or disposal
invalidate old output. Typing also revokes the download before the animation-frame
preview update; programmatic source changes are checked again on link activation.
Scrolling alone preserves an already prepared download. At most one physical
export and one Blob URL are retained; replaced/disposed URLs are revoked.

Text can become ready before the current image inventory has had its turn.
After a restart, an old loader that ignores cancellation still owns the single
physical image slot until it drains. The current preview keeps its image state
at `loading` throughout that wait, so exports wait for the current inventory
rather than presenting a premature unresolved-asset error. An image batch that
begins during export also stops publication. Starting image loading revokes any
earlier prepared download; after it finishes, prepare a new export explicitly.
Scrolling with the same source, layout and settled images retains the download.
The renderer's independent `UNRESOLVED_EXPORT_ASSET` check remains in place.

The demo opts into `FlowImageAssets({ ..., retainSourceBytes: true })` (passed as
the second constructor argument). This keeps the exact admitted immutable PNG/JPEG
bytes in the native session as well as the Canvas bitmap. The default remains
`false`, so existing Canvas-only applications keep dimension-only delivery.
Copies are serialized with native publication, and authorization is checked again
after the Blob copy. Native per-payload/aggregate budgets and export budgets remain
independent; a native payload rejection leaves that image unpublished. Image
statistics count admitted input payloads/bitmap pixels, not extra native or worker
copies and not total browser memory. The host bitmap cache retains no encoded copy.

`clear()` and `dispose()` on the image manager do not own or dispose the session.
After revoking authorization, also call the session's `reloadAssets` or recreate
it before any export; discarding Canvas bitmaps alone cannot revoke native bytes.
The demo always recreates the session when the local-file grant changes.

```sh
node --test wasm/tests/flow_assets_export.test.mjs wasm/tests/flow_preview_export.test.mjs wasm/tests/flow_export_controls.test.mjs
```

These tests exercise production image admission, export gating and download
controls with native/decoder/element doubles and real EventTarget/Blob objects.
They do not constitute browser-download, image-codec or generated-WASM acceptance.

The raster browser suite additionally executes the production preview controller,
image manager, export adapter and download controls with real PNG/JPEG codecs,
Canvas pixels and Blob URLs. Its native session and document renderer are
explicit fixtures. The restart case checks that the current blue image, rather
than retired red bytes, reaches the export boundary, and that a fresh download
works after loading. This does not establish actual HTML/PDF renderer output or
browser file-save acceptance. Run it through the existing local-source runner:

```sh
python3 wasm/tests/run_flow_assets.py --chromium /path/to/chromium
```
