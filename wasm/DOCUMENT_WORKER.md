# Cancellable document rendering off the UI thread

Import the `./document-worker` subpath to render HTML, PDF, SVG, EPUB, or
interactive HTML with the existing Rust/WASM renderer in a dedicated worker.
Importing or constructing this API starts no worker and loads no WASM on the
calling thread. The first valid render lazily starts the worker and initializes
its renderer; subsequent requests reuse that instance.

```js
import { createWorkerRenderer } from "@franken-suite/franken-markdown/document-worker";

const renderer = createWorkerRenderer();
const abort = new AbortController();
try {
  const pdf = await renderer.renderPdf("# Report\n\nOriginal Markdown.", {
    title: "Report", pageNumbers: true, metadataEpochSeconds: 0,
    page: { size: "a4", orientation: "landscape", margins: 36 }
  }, { signal: abort.signal, timeoutMs: 30000 });
  const blob = pdf.blob();
  // The host decides how to save this Blob and when to revoke any object URL.
  console.log(pdf.filename("report"), blob.size, pdf.diagnostics);
} finally {
  renderer.dispose();
}
```

The five convenience methods are `renderHtml`, `renderPdf`, `renderSvg`,
`renderEpub`, and `renderInteractiveHtml`. `render(format, source, options,
controls)` is the equivalent format-dispatched entry. Outputs retain the general
render API's bytes, MIME type, extension, source byte count, diagnostics, `text()`,
`blob()`, and `filename()` helpers. It does not add a second Markdown parser,
Canvas export, alternate typesetter, network image loader, or new core dependency.

`verifyPdf(source, options, controls)` runs the complete native PDF layout and
authoring audit through the same queue. It accepts PDF layout/resources and
returns the native page, anchor, findings and digest report; it emits no document
bytes. Source/resources are captured before queueing, and the report is bounded
to the smaller of 8 MiB UTF-8 JSON and `maxOutputBytes`. It requires matching
verification bindings and does not accept PDF/A certification settings. See
[configured PDF verification](PDF_VERIFICATION.md) for the report and options.

`searchIndex(source, { fullContent: true, profile: "commonmark-gfm" }, controls)`
builds a reader-facing index in the same worker. Full coverage includes code,
table rows, definition lists, TeX, supported HTML and referenced footnotes;
omission or `fullContent: false` keeps the heading/body-paragraph index. Results
use `fmd-search-index-v1`, with plain-text entries and actual publication anchor
IDs. A referenced note still targets the correct note when a heading occupies
its usual `fn-ID` name. Code that merely contains note syntax does not activate
an otherwise unreferenced note.

Search captures source, dialect and coverage before worker creation or queueing.
Its source limit is 4 MiB UTF-8; its complete JSON report is bounded to the
smaller of `maxOutputBytes` and the exported `SEARCH_INDEX_REPORT_LIMIT` (8 MiB).
Full indexes require matching `searchIndexFull` generated bindings and carry a
checked `fullContent: true` receipt. The worker rejects a renderer that ignores
coverage or grammar with `UNSUPPORTED_WASM_PACKAGE`; mismatched replies fail
with `WORKER_PROTOCOL_ERROR` before exposing entries. Both close the worker.
Search uses the cancellation and deadline rules below and has no main-thread
fallback. It grants no image, font, filesystem or raw-HTML permissions.

## Cancellation and lifecycle

Each renderer owns one dedicated worker and uses the existing owned RPC
transport. Only one request executes at a time. Queued requests remain on the
caller side and can be cancelled individually before dispatch. An in-flight
abort or deadline terminates the worker because synchronous WASM cannot service
a cancellation message while running. The triggering request rejects with
`ABORTED` or `TIMEOUT`; queued requests reject with `SESSION_LOST`. The renderer
then remains disposed. Explicitly construct a new renderer to continue; no
request is silently replayed and no rollback is claimed.

The default 30-second deadline includes queue wait and first-use initialization;
set `timeoutMs` per renderer or request, or use 0 to disable it. Timer delivery
still depends on the host event loop, not a real-time scheduler. `dispose()` is
immediate/idempotent and rejects pending work. This also holds when a custom
worker endpoint disposes its client while registering startup listeners: the
endpoint is retired, the request rejects with `SESSION_DISPOSED`, and no source
is dispatched. Renderer loading errors, traps,
and malformed output close the worker; there is no main-thread fallback.

Use separate instances when preview cancellation must not terminate a publication
export. The main demo does this: edits cancel obsolete preview/export work,
composition pauses scheduling, and raw source/settings checkpoints are checked
before publishing results or downloading a PDF. Buttons become **Cancel render**
and **Cancel PDF** while active. Page suspension terminates both workers, revokes
PDF URLs, clears the preview and resets raw-HTML permission while retaining source.
Back/forward-cache restoration starts a fresh preview, not a stale worker result.

## Inputs, options and limits

Source must be valid Unicode within 4 MiB of UTF-8. Options are plain data, not
accessors or silently coerced values; unknown and wrong-format fields reject.
All five formats accept supplied images (`pdfImages`) and TrueType font
slots (`fontAssets`), including variable font weight pins. Interactive HTML
retains these resources across editing and saving; its other settings follow
the narrower lightweight workspace contract. Format-specific TypeScript
declarations describe the allowlists.
Raw HTML is escaped by default; `allowRawHtml` is an explicit HTML/PDF option.
Worker rendering is not a sandbox for subsequently displaying or opening output.

All five formats accept `profile: "commonmark-gfm"` or
`profile: "gfm-plus"`. The source, dialect and resources are captured together
before queueing. Each successful output carries its acknowledged `profile`;
`publish()` retains the dialect selected for each individual target. The worker
checks the renderer's acknowledgment, and the client checks it again against the
captured request. An older facade that ignores the dialect fails with
`UNSUPPORTED_WASM_PACKAGE`; a missing or changed acknowledgment in a worker reply
fails with `WORKER_PROTOCOL_ERROR`. Either failure closes the document worker and
publishes no partial edition. Omission retains legacy rendering and outputs
without a `profile` field. Interactive HTML requires the matching configured
editing bindings to retain its grammar across edits, saving and printing.

The same five formats accept `appearance: "auto" | "light" | "dark" |
"charcoal" | "high-contrast-light" | "high-contrast-dark"`. The selected palette
is captured with source and resources, and its `appearance` receipt is checked
at both worker boundaries. Interactive HTML retains fixed palettes through
editing, Save HTML, reopening and browser printing; its reader theme toggle
continues to affect automatic documents. Explicit selection requires matching
appearance-aware bindings. See [saved document appearance](INTERACTIVE.md#appearance-in-lightweight-saved-documents).

PDF accepts `page` with `size: "letter"`, `"a4"`, `"a5"`, `"legal"`, `"tabloid"`, or explicit
`size: { widthPt, heightPt }`, optional `orientation`, and uniform or per-side
`margins`. Units are PDF points, not CSS pixels. Dimensions must be 144..14400;
margins must leave at least a 72-point content rectangle in both dimensions.
An explicit page defaults to Letter and 72-point margins. Omitting `page` preserves
the original renderer defaults. Nested geometry is validated and deeply captured
before dispatch using the same normalization and f32 bounds as the direct API.

PDF also accepts the native line-breaking refinements
`typography: { homogeneous?, antiriver?, pareto? }`, `optimalPagination`, and
`microtype: "disabled" | "protrusion" | "expansion"`. Every typography switch is
a boolean; the nested record is validated and copied before queueing. Omitted
switches and explicit `false` values preserve the renderer's defaults. Expansion
selects glyph expansion without optical-margin protrusion; protrusion retains
the renderer's combined conservative mode. These options use the same algorithms
as direct PDF rendering and are independent of worker scheduling.

HTML and interactive HTML accept `htmlFontFormat: "woff1" | "woff2" | "ttf"`
for their embedded fonts. Omission retains the WOFF1 default. EPUB,
PDF and SVG reject it. PDF typography options are rejected by
other formats. Both options are also available inside `publish()` targets.

```js
const pdf = await renderer.renderPdf(markdown, {
  typography: { homogeneous: true, antiriver: true, pareto: true },
  optimalPagination: true, microtype: "expansion",
});
const html = await renderer.renderHtml(markdown, { htmlFontFormat: "woff2" });
```

Nested typography records and booleans count toward the ingress budget before
binary snapshots or worker startup. The worker validates them again before
loading or invoking the renderer. A package with older generated function
signatures rejects requested typography or font-format changes with
`UNSUPPORTED_WASM_PACKAGE`; JavaScript does not silently discard a trailing
option that the native binding cannot consume.

PDF also accepts `running.header` and `running.footer`, each with optional
`left`, `center`, and `right` text templates, a boolean `rule`, and one decorative
`image`. Templates reach Rust unchanged and may use `{page}`, `{pages}`, `{title}`,
`{author}`, and `{date}`. The image shape is
`{ dest, position?: "left" | "right", heightPt?: number }`; its bytes belong in
`pdfImages`, including when the logo is absent from Markdown. Position defaults
to `left`; height is an optional integer from 1 through 65535 points. Rust fits
the image to the margin, preserving its aspect ratio and text clearance. Both
fitted dimensions must remain at least 0.01 pt; otherwise rendering fails with
`pdf_running_image_invalid` and a sizing remedy.

```js
const pdf = await renderer.renderPdf(markdown, {
  title: "Report", metadataEpochSeconds: 0,
  pdfImages: [{ destination: "brand.svg", bytes: logoBytes }],
  running: {
    header: { left: "{title}", rule: true,
      image: { dest: "brand.svg", position: "right", heightPt: 24 } },
    footer: { center: "{page} / {pages}" },
    skipFirstPage: true,
  },
});
```

Running templates allow 4096 UTF-8 bytes per slot and 16384 UTF-16 units together. Image
destinations trim surrounding whitespace and allow at most 4096 UTF-8 bytes.
Malformed Unicode, nested accessors, unknown fields and coerced values reject
before worker startup. `skipFirstPage: true` requires a nonempty band, rule or
image. Settings are deeply owned before queueing, and all retained nested records,
templates and destinations count toward the ingress budget before asset copies.
That memory charge counts two bytes per UTF-16 unit for retained strings; the
native per-string UTF-8 limit is checked separately.
The same shared normalizer validates the request again inside the worker. Other
document formats reject running-band settings.

SVG accepts `maxWidthPt` in 144..14400 and the same owned image/font inputs.
EPUB also accepts `customCss`, `toc`, and `tocDepth` (1..6) for styled publications
with navigation. Custom CSS is limited to 1 MiB of UTF-8 in the worker entry.
For example, with host-selected image and font byte arrays:

```js
async function exportBook(renderer, markdown, imageBytes, fontBytes) {
  return renderer.renderEpub(markdown, {
    title: "Field guide", lang: "en", toc: true, tocDepth: 2,
    customCss: "p { color: navy; }",
    pdfImages: [{ destination: "cover.png", bytes: imageBytes }],
    fontAssets: [{ slot: "body-regular", bytes: fontBytes, weight: 450 }]
  });
}
```

Advanced options require a generated WASM package built from matching source.
When the direct renderer reports `UNSUPPORTED_WASM_PACKAGE`, that code and its
rebuild explanation survive the worker boundary; the worker closes and queued
requests are not replayed. Options are never silently downgraded to fit an older
binary. The synchronous renderer APIs themselves are unchanged.

Input image/font views are copied only after ingress-budget admission, and only
those owned copies are transferred. The first request captures them before
`workerFactory` and endpoint listener registration run, so startup callbacks
cannot replace the selected image/font bytes or invalidate the request by
detaching the caller's buffers. Multi-format publications still share one copy
for each identical byte range and preserve distinct overlapping ranges.
Later requests capture their resources during the existing queue admission.
Caller buffers are never detached by the renderer; edits to options or bytes
after enqueue cannot change a queued request. Shared/detached buffers,
duplicate asset destinations/slots and malformed Unicode are rejected. Defaults
allow 32 active-plus-queued requests and 16 MiB of charged input (maximum 128
requests and 64 MiB). Images are at most 8 MiB each and 1,024 per request; fonts
are at most 32 MiB each and five slots. The aggregate ingress budget applies too.

Output is checked before transfer, default/maximum 64 MiB. Diagnostics are limited
to 1,024 records and 64 Ki UTF-16 units of combined message/reason-code text.
Optional reason `code` strings (1..128 UTF-16 units) and `scope: "document"` are
preserved. Document-scoped findings must use `start=end=0`; other findings retain
their source-bound byte ranges. Legacy diagnostics keep their original shape.
Malformed metadata closes the worker instead of silently dropping its meaning.
These limits bound ingress, copying and publication, not every temporary native
allocation or the entire WASM heap. Host-side source validation, binary copying
and rendering the resulting HTML still do work; expensive Rust rendering moves
off-thread, not every operation in a browser application.

## Packaging and verification

Serve `document_worker_entry.js` beside the assembled package under the host's
normal module-worker/CSP policy. Bundlers can supply `workerFactory`; its entry
can import `@franken-suite/franken-markdown/document-worker/worker`. The factory
must return a fresh owned Worker-compatible endpoint. Existing synchronous and
flow/book APIs remain unchanged. Both package assemblers include this entry and
its dependencies without changing WASM size budgets.

```sh
node --test wasm/document_worker.test.mjs wasm/document_worker_ownership.test.mjs wasm/demo_worker.test.mjs
node wasm/document_worker_smoke.mjs <assembled-package> <generated.wasm>
# With TypeScript installed: validate accepted and rejected public option shapes.
tsc --noEmit --strict --target es2022 --module nodenext --moduleResolution nodenext \
  --lib es2022,dom wasm/document_worker_options.typecheck.mts
```

The first command exercises actual Node worker threads and structured-clone
transfers with an explicitly identified native renderer double, plus production
demo lifecycle code with DOM/renderer doubles. Worker regressions cover geometry,
running bands and logos, EPUB publication settings, exact-view resource ownership,
queue budgets, cancellation, diagnostic metadata and package-mismatch errors.
The ownership suite separately exercises startup callbacks through a recording
endpoint, including changed/detached buffers, exact-range publication sharing,
startup failure/retry and disposal. It does not execute a worker or native
renderer. These tests do not prove typography or browser acceptance. The separate smoke gate loads the production worker entry and actual
generated WASM and compares all five formats against the existing direct API,
including supplied images for HTML/PDF/SVG/EPUB, named/custom PDF geometry, running
text/logos and first-page suppression, EPUB CSS/navigation, and document-scoped
SVG export diagnostics. Both build routes run
that gate. Native-browser iframe/CSP/download and visual acceptance remain
separate checks.
