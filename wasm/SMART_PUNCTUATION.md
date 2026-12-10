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

## Compatibility and supported surfaces

Omission, `undefined` and `false` retain the existing output and legacy binding
calls. Other values, including `null`, strings and numbers, are rejected.
Explicit `true` requires the matching `render*ConfiguredSource` exports in a
rebuilt WASM package. An older or incomplete package fails with
`UNSUPPORTED_WASM_PACKAGE` before source coercion, asset copying or asynchronous
initialization; the wrapper never falls back to literal output.

This option is available for static single-document exports. Editable HTML
refuses `true` because its saved edit runtime cannot yet retain this parsing
policy. Browser book APIs, Flow sessions and PDF verification do not accept a
smart-punctuation request. Native book builders and retained native workspaces
have their own source-aware parsing options; the browser package does not
claim those capabilities through an ignored extra option.

The added ABI exports preserve every existing positional binding signature.
Each new `renderHtmlConfiguredSource`, `renderPdfConfiguredSource`,
`renderSvgConfiguredSource` and `renderEpubConfiguredSource` accepts the
corresponding `ConfiguredAppearance` arguments followed by a boolean. The
previous appearance binding delegates with that boolean set to `false`.
