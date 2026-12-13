# Source-aware smart punctuation

Static HTML, PDF, SVG and EPUB exports accept `smartPunctuation: true`. The
native parser converts prose quotes, apostrophes, `--`, `---` and `...` into
typographic punctuation. It retains source provenance so punctuation written
with Markdown escapes or character references stays literal. Code, link
URLs, link titles and raw markup keep their existing treatment.

```js
import { renderHtml, renderPdf } from "@franken-suite/franken-markdown";

const source = String.raw`"A quoted sentence" -- it's ready...

Literal \"quotes\" and &quot;references&quot; remain straight.`;

const html = await renderHtml(source, { smartPunctuation: true });
const pdf = await renderPdf(source, {
  smartPunctuation: true,
  profile: "commonmark-gfm",
  page: { size: "a4" },
  pageNumbers: true,
});

console.log(html.smartPunctuation); // true: matching native binding ran
```

The same option works with `renderSvg` and `renderEpub`. It composes with the
selected authoring profile, appearance, host-supplied assets, navigation,
publication metadata and supported PDF layout or PDF/A settings. Diagnostics
and `sourceLength` still refer to the original UTF-8 source, including CRLF
line endings. The option changes prose rendering; it does not rewrite the
caller's Markdown string.

## Workers, publications and batches

Document workers capture punctuation settings alongside source and assets at
request admission. A later edit to the caller's options cannot change an
in-flight export. Publications select the policy separately for each target:

```js
import { createWorkerRenderer } from "@franken-suite/franken-markdown/document-worker";

const renderer = createWorkerRenderer();
try {
  const publication = await renderer.publish(source, [
    { format: "html", options: { smartPunctuation: true } },
    { format: "pdf", options: { smartPunctuation: true } },
    { format: "epub", options: { smartPunctuation: false } },
  ]);
  // Only the first two outputs carry smartPunctuation: true.
  console.log(publication.outputs.map(output => output.smartPunctuation));
} finally {
  renderer.dispose();
}
```

The `document-batch` entry accepts the same field in single-document `options`
and publication target `options`. Its scheduler uses the document worker's
validation and ownership rules. Both the worker and client check the completed
output's punctuation receipt against the captured request. A publication is
refused if any target silently dropped a requested policy.

## Verify the same PDF source policy

Single-document `verifyPdf` and document workers accept the same boolean:

```js
import { renderPdf, verifyPdf } from "@franken-suite/franken-markdown";

const options = { smartPunctuation: true, profile: "commonmark-gfm" };
const report = await verifyPdf(source, options);
const publication = await renderPdf(source, options);
console.assert(report.smartPunctuation === publication.smartPunctuation);
```

The verifier measures the source-aware document used by publication, including
heading destination changes, while retaining literal escapes and original
diagnostic byte offsets. It preserves the canonical native digest and requires
the policy acknowledgment in the native report before accepting the result.
Source, settings and supplied
resources are captured before asynchronous work. Document workers require the
receipt in both the transferred envelope and the complete report.

This requires the additive 40-argument `verifyPdfConfiguredSource` binding.
Omitted or false settings keep the existing verification calls. Unsupported
packages refuse before parsing or copying resources. Verification remains a
native layout audit, not an independent PDF decoder or archival certificate;
see [configured PDF verification](./PDF_VERIFICATION.md).

## Retained Flow sessions

`createFlowSession(source, { smartPunctuation: true })` and
`createWorkerFlowSession(source, { smartPunctuation: true })` retain this
source policy for the lifetime of the session. The readonly
`session.smartPunctuation` getter exposes it. Source editing continues
against the original Markdown; each layout reparses that source with the
retained policy. Create another session to change the policy.

Snapshots, reading pages, viewport results, hit tests and selections acknowledge
an enabled policy with `smartPunctuation: true`. Direct and worker adapters
validate these receipts before publishing results. HTML, PDF, SVG and EPUB
exports, export batches and PDF verification inherit the session policy.
Per-export overrides are refused so the exported document agrees with the
retained layout.

Enabled sessions require the eight-argument
`FmdFlowSession.withSourceOptions` constructor and the native
`smartPunctuation` getter from a matching WASM build. Missing or mismatched
support is refused; omitted and false settings keep the existing constructors
and response shape. The browser preview rebuilds its session when the setting
changes and retires results from the previous policy. See
[Flow sessions](./FLOW.md) for editing, export and worker APIs.

## Books and retained sources

Book PDF, EPUB and offline-site exports accept the same option. The `./book`
entry point retains the selected source policy across chapter/include updates,
source-set replacements, chapter previews, rendered search indexes, link checks,
parser diagnostics and assembled-PDF verification:

```js
import { createBook } from "@franken-suite/franken-markdown/book";

const session = await createBook([
  { path: "intro.md", source: '# "Introduction"\n\n{{#include shared.md}}' },
], {
  profile: "commonmark-gfm",
  smartPunctuation: true,
  includeSources: [{ path: "shared.md", source: '"Shared prose" -- ready...' }],
});
try {
  const pdf = session.renderPdf();
  const epub = session.renderEpub();
  const site = session.renderSite();
  const verified = session.verifyPdf();
  console.assert([pdf, epub, site, verified].every(output => output.smartPunctuation === true));

  session.setSmartPunctuation(false); // Reparse the retained original sources.
  console.assert(session.smartPunctuation === false);
} finally {
  session.dispose();
}
```

Policy changes rebuild source-derived documents atomically, retaining supplied
assets, publication settings and the source revision. A failed rebuild keeps
the previous book. Changing the option on a retained worker request rebuilds
its book and invalidates cached outputs; source-only deltas retain the policy
of their acknowledged capture. The `./book-worker` publication API uses one
captured policy for PDF, EPUB, site, strict link preflight and final PDF/link
verification. Workers check both capture and output acknowledgments, including
cached results and selected-chapter previews. Source-only link, diagnostic and
search operations do not inspect image, font or presentation resources.

The root `renderBookPdf` and `renderBookSite` helpers also accept the option,
including explicit include sources and disabled expansion. Root PDF/A and
appearance selection remain available through the `./book` entry point.

## Compatibility and supported surfaces

Omission, `undefined` and `false` retain the existing output and legacy binding
calls. Other values, including `null`, strings and numbers, are rejected.
For static documents, explicit `true` requires the matching
`render*ConfiguredSource` exports in a rebuilt WASM package. An older or incomplete package fails with
`UNSUPPORTED_WASM_PACKAGE` before source coercion, asset copying or asynchronous
initialization; the wrapper never falls back to literal output.

Retained books require `FmdBook.newWithSourceOptions` or
`FmdBook.fromSourcesWithOptions` and the native `smartPunctuation` getter.
The wrapper verifies the active parsed policy before using a handle.
An old or mismatched book package refuses with
`UNSUPPORTED_BOOK_SMART_PUNCTUATION`; literal defaults keep the existing
constructors. Root one-shot books use the additive
`renderBookPdfConfiguredSourceOptions` (43 arguments) and
`renderBookSitePublicationSource` (25 arguments) exports, and report
`UNSUPPORTED_WASM_PACKAGE` if they are unavailable.

Editable HTML refuses `true` because its saved edit runtime cannot yet retain
this parsing policy. Original-source book inspection and source rename also explicitly
refuse `true`; those operations work on the literal source. Book PDF verification
supports the selected policy through its retained source-aware book.

The added ABI exports preserve every existing positional binding signature.
Each new `renderHtmlConfiguredSource`, `renderPdfConfiguredSource`,
`renderSvgConfiguredSource` and `renderEpubConfiguredSource` accepts the
corresponding `ConfiguredAppearance` arguments followed by a boolean. The
previous appearance binding delegates with that boolean set to `false`.

## Real-WASM integration check

After building the matching `wasm-full` browser package on a configured DSR
host, run the source-policy smoke against that assembled package:

```sh
node wasm/book_smart_punctuation_smoke.mjs /path/to/browser-package
```

The directory must contain the browser facade/support modules and generated
`pkg/franken_markdown.js` / `pkg/franken_markdown_bg.wasm`. The runner uses the
real generated bindings and native renderer. It checks constructor arities,
source capture during initialization, included heading collisions and links,
literal escapes/code, PDF/EPUB/site output, retained policy changes and source
updates, diagnostic coordinates, search, PDF verification, determinism and the
packaged worker entry in a Node worker thread. It uses no Markdown renderer or
native-binding doubles and does not require a graphical browser.
