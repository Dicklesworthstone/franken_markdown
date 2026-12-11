# Browser book publishing

Serve the assembled WASM package over HTTP and open `demo/book.html`, or follow
**Open the book publisher** from the Flow editor's export section. The link opens
a new tab without moving or discarding the current Flow document. Download its
Markdown first to import it into a collection; there is no implicit cross-tab
transfer of source or image authority.

The workbench combines the existing Rust `FmdBook` renderer with an ordered local
collection and dedicated module workers. It adds no Markdown renderer, ZIP writer,
browser-print PDF, third-party dependency, network loader, or server-side storage.

## Markdown authoring dialects

Choose **Markdown authoring dialect** under **Typography and publishing profile**
and apply the setting to use one dialect across PDF, EPUB, offline-site exports,
and chapter or full-book previews. **CommonMark + GFM** keeps extension syntax
such as definition lists as literal paragraphs. **GFM+ authoring extensions**
enables their structured rendering. **Native default (GFM+)** preserves the
existing extension-enabled behavior and leaves the explicit option absent.

The programmatic API uses the same strict canonical names:

```js
import { createBook } from "@franken-suite/franken-markdown/book";

const session = await createBook(chapters, { profile: "commonmark-gfm" });
try {
  const pdf = session.renderPdf();
  const epub = session.renderEpub();
  const site = session.renderSite();
  const chapter = session.renderChapterPreview(0);
  console.assert([pdf, epub, site, chapter].every(output =>
    output.profile === "commonmark-gfm"));
} finally {
  session.dispose();
}
```

The dialect applies before Rust expands includes, identifies resource URLs, and
parses chapters, preserving emphasis, links and code spans across colon-prefixed
lines. It remains attached to retained source updates and source-set replacements.
It also reaches ordinary and archival
PDF exports with paper overrides, while image/font ownership, typography and
`pdfA` emission policy keep their existing contracts. Workers and multi-format
publication accept the same `BookOptions.profile`. They verify both the captured
dialect and each rendered output, so mixed renderer/worker versions cannot
silently publish another dialect. Source-only link and parser diagnostics remain
source reports and do not claim a rendered dialect.

Explicit selection requires the additive `FmdBook.newWithProfile` and
`FmdBook.fromSourcesProfiled` constructors for parse-only and expanding captures,
respectively. `FmdBook.setAuthoringProfile` changes an existing capture atomically:
a changed dialect rebuilds source parsing and diagnostics, while unchanged
dialects reuse the cached AST. Source revision, metadata, images and fonts survive;
a failed include or diagnostic check retains the previous usable capture.
An older native package fails with `UNSUPPORTED_BOOK_PROFILE` before constructing
or configuring a retained book. The root `renderBookPdf` and `renderBookSite`
helpers support the same option through the new 39-argument
`renderBookPdfConfiguredProfiled` and 24-argument
`renderBookSitePublicationProfiled` exports. Their older-package error is
`UNSUPPORTED_WASM_PACKAGE`. Unknown spellings, blank values and coercions fail
with `INVALID_OPTIONS`; omitting `profile` retains the original call signatures.

An explicit dialect, including `gfm-plus`, is saved with source-project schema
version **7**. Local-library saves, portable backups and connected-file saves
retain that version and selection. Older workbenches reject the project instead
of discarding its interpretation. Clearing the selection restores the lowest
schema required by the remaining settings. Changing the applied dialect retires
prepared downloads and cached previews; source edits retain the selected dialect.

## Source-aware punctuation API

Set `BookOptions.smartPunctuation: true` to parse typographic quotes,
apostrophes, dashes and ellipses from original chapter and include text.
The source-aware parser preserves escaped punctuation, character references,
code and destinations. It leaves source text and diagnostic byte coordinates
unchanged. The option composes with either authoring dialect and every supported
book publication setting.

```js
const session = await createBook(chapters, {
  smartPunctuation: true,
  includeSources,
});
try {
  const pdf = session.renderPdf();
  const preview = session.renderChapterPreview(0);
  const search = session.searchIndex();
  console.assert([pdf, preview, search].every(output => output.smartPunctuation === true));
  session.setSmartPunctuation(false);
} finally {
  session.dispose();
}
```

`setSmartPunctuation` reparses the retained original sources atomically. It
preserves source revision, assets and publication settings; rejection preserves
the previous usable book. Source edits and replacements retain the selected
policy. Workers capture it before initialization, keep it through source deltas,
and rebuild retained sessions and output caches when it changes. Multi-format
publication, strict navigation checks and assembled-PDF verification use the
same captured value. Successful outputs carry `smartPunctuation: true` only
when the native parsed book acknowledged it.

False and omission preserve literal punctuation and existing binding calls.
True requires the matching `newWithSourceOptions` / `fromSourcesWithOptions`
constructors and the active-policy getter; older binaries refuse with
`UNSUPPORTED_BOOK_SMART_PUNCTUATION`. The root one-shot PDF/site helpers also
support the option through their additive source-policy exports. Original-source
inspection and source renaming explicitly refuse true; rendered link checks,
diagnostics, search and PDF verification support it. See
[SMART_PUNCTUATION.md](SMART_PUNCTUATION.md) for the full API and compatibility
boundaries.

## Publication appearance

Choose **Publication appearance** under **Typography and publishing profile**,
then **Apply publishing profile**. The six presets are **Automatic**, **Light**,
**Dark**, **Charcoal**, **High contrast light**, and **High contrast dark**.
One applied selection reaches chapter and full-book previews, offline HTML sites,
EPUBs, PDF exports and proofs, and assembled-PDF layout verification. Changing
a draft leaves current output usable; applying the change retires prepared
downloads, cached previews and verification results.

**Native default** leaves the explicit option absent and preserves older-package
compatibility. **Automatic** is an explicit choice: it follows the existing
HTML/EPUB theme setting and uses a light PDF palette. Fixed presets override the
publication palette across formats, independently of the chosen font family.
Selecting a preset does not restyle the workbench itself or start a render.

The programmatic option is `BookOptions.appearance`, with the canonical names
`auto`, `light`, `dark`, `charcoal`, `high-contrast-light`, and
`high-contrast-dark`. Native sessions, workers and multi-format publications
acknowledge an explicit selection on their outputs. Missing native support or
a mismatched acknowledgement fails with `UNSUPPORTED_BOOK_APPEARANCE`; an older
package cannot silently export its default palette instead.

Source projects, local-library saves, connected-file saves, source ZIPs and
portable backups preserve applied appearance settings. An explicit preset,
including `auto`, requires source-project schema version **8**, so older
workbenches reject a project they cannot reproduce. Reopening restores the
selector and publication settings together. **Native default** removes only
the explicit appearance when applied; **Use native defaults in draft** resets the
complete publishing profile after Apply. **Discard** reloads the applied profile.

## Parser diagnostics for published chapters

**Check expanded chapter parsing** in the workbench reports parser warnings for
the actual chapter text after include expansion and resource-path rebasing.
This includes `inline_work_limit`, `inline_depth_limit`, `emphasis_work_limit`,
`emphasis_depth_limit`, `block_depth_limit`, `unclosed_fence`, and
`malformed_reference`. Emphasis limits preserve already-resolved styles and
links while leaving remaining or surplus delimiters as literal text. Inline
tokenizer work/depth limits instead render the entire affected run literally,
so a successful export can still need author review.

The same check is available through the public book API:

```js
import {
  checkBookSourceDiagnostics,
  parseBookSourceDiagnosticsReport,
} from "@franken-suite/franken-markdown/book";

const result = await checkBookSourceDiagnostics(chapters, { includeSources });
const report = parseBookSourceDiagnosticsReport(result.bytes,
  chapters.map(chapter => chapter.path)); // captured book-relative paths
for (const chapter of report.chapters) {
  for (const diagnostic of chapter.diagnostics) {
    console.log(chapter.path, diagnostic.code, diagnostic.start, diagnostic.end);
  }
}
```

`BookSession.sourceDiagnostics()` reads the diagnostics retained with its current
parsed source revision, without reparsing or rendering. Source updates publish
the AST and diagnostics together; rejected edits keep both previous versions.
`worker.render(chapters, "diagnostics", { includeSources })` offers the same
source-only check with worker cancellation. Image/font bytes and presentation
properties are not read or transferred. Each complete report is bounded to
4096 chapters, 4096 diagnostics and 4 MiB; excess reports fail explicitly.

Search, link and parser-diagnostic reports use Rust's canonical chapter names.
Their readers accept the original captured spellings, including `./guide.md`,
backslash separators and contained `..` segments, while still requiring every
reported chapter in its exact reading order. Literal percent escapes and
Unicode spelling remain significant; paths are never URL-decoded. Duplicate
aliases, paths escaping the book root and reports for different chapters fail.
Retained sessions bind these reports to their current source capture. Original
diagnostic selections resolve canonical source ranges back to the submitted
editor paths without renaming files or changing source-update identities.

The versioned JSON uses `coordinateSpace: "expanded_chapter"`. Each range is a
UTF-8 byte range in that chapter's expanded, rebased text. It is not an original
include-file range or a JavaScript editor selection. The workbench opens the
publishing chapter without guessing a source selection. Source changes retire
old results and prepared downloads. These parser warnings complement link and
accessibility checks; they are not a PDF/EPUB conformance verdict.

This additive API requires a rebuilt WASM package with
`FmdBook.sourceDiagnostics`. Older packages return
`UNSUPPORTED_BOOK_SOURCE_DIAGNOSTICS`, and ordinary rendering stays available.

## PDF render diagnostics

Matching browser packages attach a deeply immutable `diagnostics` array to each
book PDF output. It describes the layout that produced those exact bytes:
missing or unsupported images, font coverage, math/shaping fallbacks, inline
math fitting and final pagination limitations. Ordinary exports show the first
findings; PDF proofs and complete editions show up to 100 findings and retain
the complete admitted report on the proof or edition state.

```js
import { createBook } from "@franken-suite/franken-markdown/book";

const session = await createBook(chapters, { images, includeSources });
try {
  const pdf = session.renderPdf();
  if (pdf.diagnostics === undefined) {
    console.log("This native package cannot report PDF rendering findings.");
  } else {
    for (const finding of pdf.diagnostics) {
      console.log(finding.code, finding.message);
    }
  }
} finally {
  session.dispose();
}
```

An empty array means the renderer reported no findings. Absence means an older
native package cannot produce this report; it is never converted to a clean
verdict. Render failures and malformed new reports do not trigger a second
legacy render. The retained book remains usable after a failed export.

Reports stay with ordinary and PDF/A outputs, export-local paper settings,
worker transfers, retained-cache hits and atomic multi-format publications.
Warnings survive native-handle disposal and later EPUB/site exports. Cache
admission charges both PDF bytes and the serialized diagnostic payload.

These are document-level findings with `start = end = 0`; they do not claim
an original chapter/include location. Parser diagnostics remain separate and
keep their expanded-chapter coordinates. Clean navigation checks and PDF/A
writer receipts do not certify rendering fidelity or conformance.

The browser report admits at most 4096 findings, 4 MiB of JSON and 2048 UTF-8
bytes per message. Native shortening or omission adds
`book_render_diagnostics_truncated` explicitly. Report and message text is
displayed as text, never interpreted as HTML.

The additive raw bindings are `FmdBook.renderPdfReported()`,
`renderPdfWithPageReported(geometry)` and
`renderPdfArchivalReported(profile, strict, geometry)`. They return the existing
owned `FmdRenderResult`; raw callers must free it after reading its bytes and
`diagnosticsJson()`. The public book adapter handles that ownership. Native
Rust callers can use `BookRenderer::render_pdf_reported()`,
`render_pdf_with_options_reported()` or `render_pdf_pdfa_reported()` and receive
`BookPdfRenderReport { bytes, pagination, warnings }` without browser display
truncation. Reporting reuses loaded font faces, actual measured lines and the
final pagination result; it performs no diagnostic-only second layout.

## Running logos in the book API

The programmatic `book`/`book-worker` APIs accept a header or footer
`image: { dest, position?, heightPt? }` inside `options.running`. Supply its bytes
in `options.images`; `dest` is a book-root asset key, so a logo need not appear in
a chapter. Position is `left` by default or `right`. Height is an optional positive
integer in points (1..65535); omission lets the native renderer fit the margin.
Both fitted dimensions must remain at least 0.01 pt. A smaller result fails with
`pdf_running_image_invalid`; increase the height, available width or margin, or
choose artwork with a less extreme aspect ratio.
Settings and exact byte views are captured before initialization or worker
transfer. The additive `FmdBook.setPdfOptionsWithRunningImages` binding admits the
complete PDF settings profile transactionally. Old packages reject requested
logos before creating a book; ordinary text-only calls keep their existing ABI.
Changed logo configuration invalidates retained exports like other PDF settings.
These programmatic options do not add logo controls to the book workbench UI.

## Root PDF helper

The root package's `renderBookPdf(files, options)` also supports advanced PDF
typography, optimal pagination, and running text or logos. It uses the same
`FmdPdfRenderOptions` shape as the single-document `renderPdf` helper:

```js
import { renderBookPdf } from "@franken-suite/franken-markdown";

const pdf = await renderBookPdf([
  { path: "guide/start.md", source: "# Start\n\n[Next](../end.md#end)" },
  { path: "end.md", source: "# End\n\nFinal results." },
], {
  title: "Manual",
  metadataEpochSeconds: 0,
  typography: { homogeneous: true, antiriver: true, pareto: true },
  optimalPagination: true,
  microtype: "expansion",
  pdfImages: [{ destination: "brand.svg", bytes: logoBytes }],
  running: {
    header: { image: { dest: "brand.svg", position: "right", heightPt: 24 } },
    footer: { center: "{page} / {pages}", rule: true },
    skipFirstPage: true,
  },
});
```

The root helper takes image bytes in `pdfImages`; retained `book`/`book-worker`
options use `images` and their existing token-string typography setting. These
are separate option types. Root book source, settings, geometry, and exact asset
views are captured before asynchronous initialization. Nested typography and
running records reject accessors, unknown fields, and invalid value types.
Running templates allow at most 4096 UTF-8 bytes per slot and 16384 UTF-16 units
in total; image destinations allow 4096 UTF-8 bytes. All assets remain explicit
host inputs.

The new `renderBookPdfConfiguredAdvanced` binding routes these settings through
the ordinary book renderer, preserving chapter-relative links and images.
Older generated packages report `UNSUPPORTED_WASM_PACKAGE` before initialization
when a requested feature needs this binding. Ordinary requests keep the original
eight-argument binding; requests for paper, assets, fonts, or earlier configured
settings keep the existing 29-argument binding. Book contents and page numbers
remain enabled by default, and omitted, empty, or disabled new settings do not
change output.

## Body baseline grids

Both root `renderBookPdf(files, { baselineGridPt: 14 })` and retained
`createBook(files, { baselineGridPt: 14 })` support the shared PDF body grid.
The `book-worker` options retain the same setting across source updates.
Spacing must be `1`..`144` points (rounded to `0.001` pt); omitted or `0` disables
it. An enabled grid cannot be combined with `fitToPages`. Paper overrides,
ordinary PDF and archival exports preserve it, and changing spacing invalidates
retained publication output. The root helper requires `renderBookPdfConfiguredGrid`;
retained books require the additive `FmdBook.setBaselineGridPt` method. Older
packages reject an enabled setting, while default requests keep existing ABIs.
See [grid geometry and host admission](README.md#pdf-baseline-grids) for the
body/figure/running-band policy and exact compatibility boundaries.

The workbench exposes this setting under **Typography and publishing profile**.
Enter the PDF body baseline spacing, clear any page-count target, then Apply.
The applied grid travels with PDF proofs, exports, local-library saves,
source-project downloads and portable backups. Source edits retain it; changing
spacing invalidates prepared outputs. Projects with an enabled grid use source
schema version 6, so older workbenches reject them until upgraded. Blank or `0`
disables the grid and keeps the minimal schema needed by the remaining settings.

The same panel exposes **Strict pagination**, which also enables optimal
pagination. A PDF export fails with the native pagination diagnostic if that
layout cannot be completed. A restored strict setting remains selected when
other typography controls change; deselect it explicitly to return to the
ordinary pagination policy. This setting is independent of PDF/A strict writer
policy.

**PDF text and table spacing** exposes the shared theme's literal line height
and table padding. Enable theme spacing to use the theme values, or enter a
body line-height multiplier (`1`..`4`), horizontal table padding, or vertical
table padding (`0`..`8` em per side, measured against the table font size).
Entering an override enables theme spacing. Blank fields restore the theme
value; zero table padding removes that padding. Clear all three overrides
before turning theme spacing off. This controls PDF layout independently of
the baseline grid. **Link PDF footnote numbers back to their first citation**
adds return navigation from each note to its first body reference.

These controls use the existing native typography settings and project format.
Apply commits the whole valid draft at once; invalid values remain editable
without changing the applied profile. Editing one control preserves unrelated
loaded settings, including duplicate token order and the renderer's last-value
semantics. **Use native defaults in draft**, followed by Apply, removes every
publishing override. Source projects and portable backups restore the controls
along with their applied settings; resource authorization is unchanged.

## Complete workflow

Add `.md`/`.markdown` files, PNG/JPEG/SVG image files, or a folder. Folder import
strips the one selected root and preserves nested paths. Other extensions are
ignored and counted. Imports append only after the complete batch is valid;
duplicate keys, malformed UTF-8, over-budget data, and edits during an asynchronous
read refuse the import without replacing existing source. File-picker order is
not assumed to be reading order: move chapters up/down explicitly.

Create, edit, rename, reorder, or remove chapters. Relative links and images use
the book-relative path: `guide/start.md` referencing `figure.svg` needs an
explicitly supplied `guide/figure.svg`. Renaming does not rewrite links. The core
owns cross-chapter resolution, transclusion, and format-specific validation;
this UI does not guess those semantics or silently fetch missing resources.

Choose title, author, language, font family/scale, theme, contents, and PDF page
numbers. Prepare a merged PDF, EPUB, or HTML-site ZIP, then click the separate
Download link. An edit, reorder, import, image revocation, cancellation, or page
suspension retires the prepared result. Response identity and the current UI/model
snapshot are checked again before publication and download activation.

## Keep the source

**Prepare source ZIP** downloads all chapters and include-only files as an
editable `sources/` tree, together with `book.fmdbook.json` for reading order,
roles and applied settings. It works without direct folder access or WASM and
preserves unchanged BOMs and line endings. It contains source only; use portable
backup for images and fonts. See [source ZIP and connected folders](BOOK_DIRECTORY.md).

After editing those extracted files externally, choose **Reopen editable source
folder**, select the folder containing `book.fmdbook.json` and `sources/`, and
review it before reopening. Current files supply the text; the manifest restores
source roles, reading order and applied settings. Missing or ambiguous paths fail
without replacing the book. Reopening clears old image/font grants and requires
confirmation; unrelated files are ignored without being read. Opening the JSON
alone continues to restore its embedded source snapshot.

The collection starts in memory with **autosave off**. The optional local book
library adds named saves, recent revision recovery, and opt-in autosave; see
[LIBRARY.md](LIBRARY.md) for its conflict and retention rules. Keep a downloaded
source project as a separate backup before leaving. `book.fmdbook.json` records
ordered source paths/text, source roles, and settings. Chapter-only projects keep
schema version 1; include-only files require version 2, PDF paper settings
version 3, publishing profiles version 4, PDF/A emission settings version 5,
an enabled PDF baseline grid version 6, an explicit Markdown authoring dialect
version 7, and an explicit publication appearance version 8. The current workbench
reads all eight versions and writes the lowest version that preserves the applied settings.
It is plain unencrypted JSON. Images, fonts,
worker state, handles, and access grants are deliberately excluded. Keep original
image files separately. Reopening a project requires confirmation, clears all
previous image grants, and refuses replacement if edits occur while reading or
confirming. Reauthorize images before publishing the restored book.

Prepare selected source remains available when WASM cannot load or publishing
settings are invalid. A half-edited invalid path gets a safe fallback filename.
Untouched imported BOMs and CR/LF bytes survive textarea newline normalization;
edited text follows the textarea's LF convention. Returning to the original view
restores the original bytes. Invalid typed Unicode is retained visibly but must
be repaired before UTF-8 publication. No operation overwrites an existing disk
file; preparing an object URL is not proof that a download completed.

The workbench admits 128 chapters and 128 include-only sources, 4 MiB per file
and 16 MiB combined source plus paths; 128 images, 8 MiB each and 32 MiB total. Source projects have a 64 MiB JSON
ceiling (escaping can make JSON larger than source). An unusually escape-heavy
collection that exceeds it can still be downloaded file by file. Projects
are not encrypted vaults or substitutes for backups. Page hiding revokes URLs and
images; back/forward cache retains only the in-memory source collection.

## Worker API

```js
import { createBookWorker } from "@franken-suite/franken-markdown/book-worker";
const publisher = createBookWorker();
try {
  const output = await publisher.render([
    { path: "start.md", source: "# Start\n\n[Next](end.md)" },
    { path: "end.md", source: "# End" }
  ], "epub", { title: "Manual", toc: true });
  // output.bytes, output.blob(), output.mimeType and output.extension
  // Let the host explicitly offer the Blob for download.
} finally {
  publisher.dispose();
}
```

`render(files, format, options, { signal })` accepts `pdf`, `epub`, or `site` and
the existing `BookOptions`. One export owns one worker. Concurrent calls reject
with `BOOK_BUSY`; there is no unbounded queue. `cancel()`, an AbortSignal, or
`dispose()` terminates the worker, including synchronous Rust work. Cancellation
and errors leave the client reusable until disposal. Each export starts a fresh
WASM instance; this trades repeated startup cost for simple ownership and reliable
cancellation. No engine initialization occurs on the UI thread.

Chapter text is immutable and asset views are copied before any asynchronous
startup. Only private copies are transferred, never the caller's buffers. The
shared book facade now rejects malformed Unicode and snapshots images/fonts
across its own asynchronous initialization too. Returned bytes are transferred
as an owned view, never the larger backing WASM memory.

The worker deadline defaults to 120000 ms (configurable 1..600000). Returned output
is capped at 128 MiB; `maxOutputBytes` may lower that ceiling. This is an output
admission limit, **not a bound on the Rust renderer's temporary heap**. Native
book ingress limits remain separate from the smaller workbench limits.

## Shared snippets and include-only sources

The book facade expands `{{#include relative/path.md}}` directives through the
existing Rust transclusion engine before parsing. This applies to `createBook`,
the one-shot PDF/EPUB/site helpers, and worker exports and previews. Chapters can
include other selected chapters. Missing files are errors, never network or
filesystem requests. Rebuild the matching Rust/WASM package to use this feature;
an older `FmdBook` without `fromSources` refuses expansion rather than silently
publishing literal directives. Books without directives or extra sources retain
the original constructor path.

For reusable fragments that must **not** become chapters, supply `includeSources`
in `BookOptions`. The source strings may contain arbitrary UTF-8 text, including
code snippets in `.txt` or `.rs` files. They are not image/font authorizations.

```js
import { createBookWorker } from "@franken-suite/franken-markdown/book-worker";
const publisher = createBookWorker();
try {
  const output = await publisher.render([
    { path: "guide/start.md", source: "# Manual\n\n{{#include ../parts/shared.md:example}}\n" }
  ], "epub", {
    title: "Manual",
    includeSources: [{
      path: "parts/shared.md",
      source: "<!-- ANCHOR: example -->\nA shared explanation.\n<!-- ANCHOR_END: example -->\n"
    }]
  });
  // One chapter, not two. Offer output.blob() for explicit download.
} finally {
  publisher.dispose();
}
```

The same options work with the retained `createBook` session. Set
`expandIncludes: false` to preserve literal directives or supply already expanded
source. Nonempty `includeSources` with expansion disabled is an error. The raw
`FmdBook` constructor and Rust `BookRenderer::new` remain parse-only; their
explicit expansion APIs are `FmdBook.fromSources` and
`BookRenderer::from_sources`.

Nested include paths resolve relative to the file containing each directive.
Paths are case-sensitive, literal book-relative names: `%` and `#` are filename
characters, not URL escapes or fragments. Absolute paths, schemes, controls and
root escapes are rejected. Named snippets and line selectors such as `:3:8` or
`:3:` reuse the existing Rust rules. Fenced and indented examples remain literal.
No JavaScript Markdown/include parser is used.

As in the native book command, relative links and image URLs in an included
snippet resolve from the source file that defines the destination. A fragment
such as `#details` still addresses the containing chapter. Source inspection
continues to inspect only the original published chapters, not include-only files
or an expanded resource bundle. Its source-navigation targets use chapter paths,
not positions in the mixed source list.

Chapter and resource strings are validated and snapshotted before asynchronous
initialization or worker dispatch. They share the API's 4096-source and 64 MiB
UTF-8 text/path limits. Rust separately bounds expanded chapter text/paths to
64 MiB, original text plus include scans to 64 MiB, and the whole book to
4096 include resolutions. Each expansion retains its depth-16 limit. A closed
line selection scans through the end of its last requested line. Open-ended
ranges, whole-file includes and named snippets charge the full source. `sourceLength`
counts each originally supplied chapter/resource string once, excluding paths.

## Author shared sources in the workbench

Use **New include-only source** for an editable shared fragment, or the explicit
**Add include-only UTF-8 files** / **Add an include-source folder** pickers for
existing snippets. The ordinary Markdown/image import remains unchanged: it does
not read arbitrary code or text files. The include pickers interpret every
selected file as UTF-8 text, never an image or font grant; invalid encoding refuses
the complete batch. Folder imports preserve paths beneath one selected root.
Keep binary assets in the separate image picker.

The source list labels fragments with `[include]`; only chapters receive reading
order numbers. **Source role** changes a Markdown file between chapter and
include-only without modifying its source. A `.rs` or `.txt` source cannot become
a chapter until renamed to `.md` or `.markdown`. Resource paths share the same
namespace as chapters, so a duplicate cannot silently replace a chapter or snippet.
The workbench deliberately uses its stricter portable path policy (no `%`, `#`,
dot segments, or reserved characters), even though the lower-level API accepts
some of those literal filename characters.

For example, keep `guide/start.md` as a chapter containing
`{{#include ../parts/shared.md}}`, and mark `parts/shared.md` as include-only.
All PDF/EPUB/site exports and book previews receive the two source groups through
the same `BookOptions.includeSources` route. Only `guide/start.md` becomes a
chapter. Nested include interpretation remains in Rust. Renaming/removing a
source does not rewrite references; missing includes remain explicit errors.

Find/replace searches both roles, including code fragments. Reviewed replacements
and their undo/redo preserve roles, paths, order, and unmatched original bytes.
Project downloads and local-library saves/recovery use the same versioned source
codec, retaining include-only content and roles but no image authorization. A
collection containing only snippets can still be edited and saved; publication
requires at least one chapter. Selected-source downloads remain available without
WASM and preserve the original filename extension and UTF-8 bytes.

Changing a source role or editing a snippet invalidates prepared exports,
previews, inspection reports, and pending source operations just like a chapter
edit. Programmatically changed role controls are included in the download and
revision checkpoints even without a DOM input event. Reopening still requires
confirmation and revokes all images; page suspension retains only in-memory source.

## Verification

```sh
node --test wasm/tests/book_session.test.mjs wasm/tests/book_worker.test.mjs \
  wasm/tests/book_collection.test.mjs wasm/tests/book_controls.test.mjs \
  wasm/tests/book_package.test.mjs wasm/tests/book_includes.test.mjs \
  wasm/tests/book_site_preview.test.mjs \
  wasm/tests/book_resource_collection.test.mjs wasm/tests/book_resource_controls.test.mjs
```

The tests use real adapters/controller, native Node File/Blob/object URLs and
explicit engine, DOM, and transport doubles. Package inventory checks are static.
They do not prove generated-WASM rendering, native-browser module workers, IME,
visual output, or publication-format conformance. Run the project's DSR-managed
WASM build/parity gates and browser acceptance before claiming those properties.
Both existing package assemblers include the worker, its dependencies and demo.
