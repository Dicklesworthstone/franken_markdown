# Verify the PDF layout you configured

`verifyPdf` exposes the complete native PDF verification pipeline through the
browser facade and document worker. It accepts the same page, typography,
source punctuation, authoring-profile, running-content, image, and font settings used for PDF export.
The report includes the resulting pages and text runs, internal-anchor checks,
parser findings, render warnings, overflow findings, and a deterministic digest.

```js
import { createRenderer } from "@franken-suite/franken-markdown";

const renderer = await createRenderer(wasmBytes);
const options = {
  profile: "commonmark-gfm",
  smartPunctuation: true,
  font: "serif",
  baseFontSize: 12,
  page: { size: "a4", margins: { leftPt: 64, rightPt: 64 } },
  typography: { themeSpacing: true, lineHeight: 1.4 },
  footnoteBacklinks: true,
  running: { footer: { right: "{page} / {pages}" } },
};

const report = await renderer.verifyPdf(markdown, options);
console.log(report.verdict, report.page_count, report.anchors.unresolved);
for (const finding of report.findings) {
  console.log(finding.code, finding.detail);
}

const publication = await renderer.renderPdf(markdown, options);
```

The direct `verifyPdf(markdown, options)` export is also available. Verification
and publication are separate native passes. Each call owns its captured source,
settings, and exact image/font byte ranges before asynchronous initialization
yields. Keep the source and resources unchanged between calls when comparing
their results; there is no shared parse cache or combined audit/export operation.

`smartPunctuation: true` applies the same source-aware parsing policy as PDF
publication. The measured text and internal destinations reflect typographic
quotes, apostrophes, dashes and ellipses; Markdown escapes, character references,
code and literal destinations keep their source meaning. Parser findings still
refer to the original UTF-8 bytes, including BOMs and CRLF line endings. The
native verifier acknowledges its policy with `smartPunctuation: true` in the
returned report. The facade requires that acknowledgment; a matching export name
and arity without a receipt cannot silently fall back to literal verification.
Omission and `false` retain the existing literal parsing and legacy binding calls.

In the main browser demo, open **EPUB, SVG and PDF layout** and choose
**Verify PDF layout**. The check uses the same source, dialect, images and
page options as **Download PDF**. The status shows the measured page count
and first finding. **Download PDF verification report** saves the complete
JSON report. Changing the draft or its settings retires an older report.

## Use a worker for document-sized layouts

```js
import { createWorkerRenderer } from "@franken-suite/franken-markdown/document-worker";

const renderer = createWorkerRenderer({
  maxOutputBytes: 4 * 1024 * 1024,
  timeoutMs: 15_000,
});

try {
  const report = await renderer.verifyPdf(markdown, options, {
    signal: abortController.signal,
  });
  console.log(report.pages.map(page => ({
    number: page.number,
    text: page.runs.map(run => run.text).join("\n"),
  })));
} finally {
  renderer.dispose();
}
```

Verification shares the document worker's queue, ingress accounting, deadlines,
and cancellation protocol. It returns the same report shape as the direct API.
Queued requests can be cancelled independently. Cancelling a request already
running in WASM terminates the owned worker and closes that renderer; create a
new renderer for later work. Host buffers are copied, never transferred away.
The report crosses the worker boundary as an exact owned UTF-8 JSON buffer and
is checked again against its source length, selected profile and source punctuation
policy before delivery. Both the worker envelope and complete report must
acknowledge a requested punctuation policy; mixed older packages cannot silently
return a literal-text audit of a smart-punctuation publication.

## Verify a persistent Flow session

Flow editing sessions expose the same configured verifier through
`session.verifyPdf(options, token)`. The result wraps the complete native report
with the captured source/layout revisions, source byte length, session font and
authoring profile, and image counts. The same method is available on a
`WorkerFlowSession`, with optional cancellation and deadline controls.

```js
import { createWorkerFlowSession } from "@franken-suite/franken-markdown/flow-worker";

const session = await createWorkerFlowSession(markdown, {
  profile: "commonmark-gfm",
  font: "serif",
});
const printSettings = {
  page: { size: "a4", margins: { leftPt: 64, rightPt: 64 } },
  typography: { themeSpacing: true, lineHeight: 1.4 },
  running: { footer: { right: "{page} / {pages}" } },
};

try {
  const token = session.token;
  const checked = await session.verifyPdf(printSettings, token, { timeoutMs: 15_000 });
  console.log(checked.revision, checked.report.verdict, checked.report.digest);
  const publication = await session.exportDocument("pdf", printSettings, token);
  // Both calls acknowledge this exact source/layout token or reject as stale.
} finally {
  session.dispose();
}
```

For synchronous editing on the current thread, use `createFlowSession` from
`@franken-suite/franken-markdown/flow` and omit the third control argument.
Verification itself remains asynchronous. It shares the direct session's
publication slot: overlapping verification/export calls reject with
`EXPORT_BUSY`; worker sessions serialize them through their owned queue.

Flow captures the retained original Markdown, its immutable grammar and font,
and the complete authorized image inventory, including images outside the
current viewport. Explicit `pdfImages` can supply running-band logos absent from
Markdown. Their exact byte ranges and nested page/typography/running settings
are copied before asynchronous work or enqueue returns. Resolve pending session
images before verification; unresolved images and conflicting payloads for the
same destination fail exactly as they do for Flow PDF export. No image URL is
fetched. This is stricter than the stateless renderer's missing-image findings.

Keep both revisions unchanged between verification and export. Source edits,
asset completion or reflow invalidate the token; verification neither updates
the session nor retries against newer source. A direct verification also rejects
if the session changes or is disposed while its renderer is pending. The report
is owned by its caller and does not share mutable backend storage.

`supportsPdfVerification` reports adapter support. Older worker adapters report
`false` and reject verification locally while their existing editing/export
methods remain usable. A matching generated WASM package is still required when
the adapter reports `true`; a missing configured verifier fails explicitly.

Flow retains its 4 MiB UTF-8 source, 1024-image, 8 MiB per-image and 32 MiB combined
image limits. `maxOutputBytes` in `FlowPdfVerificationOptions` bounds the entire
report as escaped UTF-8 JSON, including additional native fields; its default and
maximum are 8 MiB. Report nesting beyond 64 levels is refused.
This limit is separate from PDF publication byte limits and is not a native heap
ceiling. A report over budget is rejected whole, and the session remains usable.

Worker requests charge explicit assets to the existing queue budget before
copying them. The report crosses the boundary in one exact owned UTF-8 buffer;
the receiver validates its schema, profile, font and captured revisions before
accepting state or starting queued edits. Cancelling queued verification leaves
the active request alone. Cancelling or timing out verification already running
terminates the worker, loses that session and rejects queued work without replay.

## Verify from the Flow Canvas editor

The shipped `demo/flow-canvas.html` editor includes **Verify PDF layout**,
**Cancel verification**, and **Download full verification report**. Apply the
PDF settings first, then verify when the current preview and authorized images
are ready. Verification uses the same captured source, dialect, font, page,
typography, continued-footnote/pagination controls and complete image inventory
as the editor's PDF publication. It never substitutes the accessibility subset
or an HTML audit when configured verification is unavailable.

The panel shows the native page count, anchor totals and findings. Its visible
finding list is bounded to 100 entries and 2,000 characters per entry. Download
retains the complete native report, including all findings, page text runs,
digest and additional native fields, subject to the whole-report 8 MiB ceiling.
Preparing a report does not automatically download it.

Editing, applying or drafting settings, changing image authorization, restarting,
and document replacement withdraw stale findings and revoke the report download.
Scrolling an unchanged document preserves its report. Verification shares the
preview controller's physical publication slot, and it carries a 15-second
worker deadline. Ordinary typing discards a late result without aborting its
worker; explicit cancellation reaches the captured request. A running worker
cancel or timeout can lose that session, requiring an explicit preview restart.
The editor source and last successful pixels remain available.

This interface uses the existing native layout audit. It does not render and
independently decode a PDF file, certify PDF/A or PDF/UA, or replace generated-WASM
and real-browser qualification.

## Report and option semantics

The native report retains schema version `"1"` and target `"pdf"`:

- `verdict` is `"clean"` or `"findings"`.
- `page_count` and `pages` describe the measured layout. Each numbered page
  contains `text`, `x`, `y`, `size`, and `kind` runs in points.
- `anchors.resolved` and `anchors.unresolved` describe internal destinations.
- `findings` retains native codes and details, including parser degradation with
  original source byte offsets.
- `digest` is the native FNV-1a change detector for the canonical report. It is
  not a cryptographic signature. Explicit `profile` and `appearance` selections,
  and enabled `smartPunctuation`, are acknowledged as additional properties
  without changing that digest. The underlying transformed text and navigation
  already participate in the native report.

`appearance` uses the same six native publication palettes as PDF export:
`"auto"`, `"light"`, `"dark"`, `"charcoal"`, `"high-contrast-light"` and
`"high-contrast-dark"`. Direct calls, document workers and Flow verification
capture the selection with the other print settings. Flow acknowledges it in
both the result envelope and its `report`. This configures the native layout
audit; it does not constitute a color-contrast certificate or recolor Canvas.

Running bands use the same margin and supplied-image admission as publication.
They are absent from the verifier's body text-run list. `fitToPages` uses the
same fitting solver as browser export and reports the actual resulting count;
it does not add a separate hard page-count policy. Baseline grids cannot be
combined with a page-fit target. Strict-pagination errors retain their native
`PAGINATION_*` code and reason; verification never retries with weaker settings.

Explicit title, author, language, and TOC settings override source frontmatter
using the same precedence as browser PDF export. Missing assets remain native
render findings; the API does not fetch URLs or access filesystem paths.

This is a native layout and authoring audit. It neither emits nor independently
decodes a PDF file and does not certify PDF/A or PDF/UA conformance. Accordingly,
`pdfA`, `pdfAStrict`, CSS, HTML font embedding, and other-format options are
rejected. The existing `accessibilityAudit` remains the original default-layout
authoring subset and keeps its existing grammar-only options.

## Bounds and package compatibility

Stateless direct calls admit at most 32 MiB of UTF-8 source, 4096 image entries, five font
slots, 32 MiB per resource, and 128 MiB of combined image/font bytes. Image
destinations are unique, at most 8 KiB each and 64 KiB combined. Explicit or
inherited title, author, and language values are bounded to 4096 UTF-8 bytes.

Document workers retain their tighter publication limits: 4 MiB of UTF-8 source, 1024
images, 8 MiB per image, 32 MiB per font, and the configured queue byte budget.
The complete report is bounded to 8 MiB of UTF-8 JSON; a document worker also applies its
`maxOutputBytes`, whichever is smaller. An over-budget report fails as a whole.

The facade requires a matching generated WASM package with the 38-argument
`verifyPdfConfigured` export. Older or incomplete packages fail explicitly with
`UNSUPPORTED_WASM_PACKAGE` before initialization or payload copying. They do not
fall back to a default-layout or accessibility-only report. A source checkout
alone does not update an existing generated package.

An explicit appearance, including `"auto"`, requires the additive 39-argument
`verifyPdfConfiguredAppearance` binding. Omitted appearance retains the original
binding. Mixed older renderer/worker packages must acknowledge the selected
palette or fail with `UNSUPPORTED_WASM_PACKAGE`.

Enabled source punctuation requires the additive 40-argument
`verifyPdfConfiguredSource` binding: the existing appearance arguments followed
by the boolean source policy. Older binding signatures remain unchanged.
Missing or truncated source-aware bindings fail before source coercion, resource
copying or initialization. An explicit `false` does not require the new export.

## Regression coverage

Rust tests under `src/wasm_abi/pdf_page/verify/tests.rs` compare the complete
report with the native verifier using configured resources, profiles, page
fitting, grids, running bands, parser diagnostics, and strict failures. The
source-aware cases also cover literal escapes and entities, heading collisions,
original diagnostic offsets, unchanged disabled output and publication parity.

`pdf_verification_api.test.mjs` compares verification's option conversion with
the production PDF export route using generated-binding doubles.
`pdf_verification_worker.test.mjs` uses real worker threads and an explicit
renderer double to check ownership, protocol, cancellation, and budgets,
including missing or forged punctuation receipts on each side of transport.

`flow_pdf_verification.test.mjs` and `flow_pdf_verification_worker.test.mjs`
cover persistent-session capture, revisions, complete assets, report ownership,
byte budgets, capability negotiation, cancellation and malformed responses using
explicit native-session doubles. The demo tests
`tests/flow_preview_verification.test.mjs`,
`tests/flow_pdf_verification_controls.test.mjs` and
`tests/flow_publication_controls.test.mjs` exercise the production preview
admission, report controls and shared publication path with explicit native and
DOM doubles. They check settings/source/resource parity, stale ownership,
cancellation controls, complete report downloads, failure recovery and package
assembly. `flow_pdf_verification_types_test.mts` covers
the direct/worker declaration surface. These JavaScript and declaration tests do
not substitute for generated-WASM execution.

```sh
node --experimental-vm-modules --test --test-concurrency=1 \
  wasm/pdf_verification_api.test.mjs wasm/pdf_verification_worker.test.mjs \
  wasm/flow_pdf_verification.test.mjs wasm/flow_pdf_verification_worker.test.mjs
```

With TypeScript installed, check the direct and worker API declarations:

```sh
tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext \
  --lib ES2022,DOM,DOM.Iterable wasm/flow_pdf_verification_types_test.mts
```
