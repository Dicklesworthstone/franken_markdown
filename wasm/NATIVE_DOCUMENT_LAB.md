# Native Document Lab in portable workspaces

**Document Lab** connects the portable native editor to the embedded engine's
`documentStats`, `accessibilityAudit`, `verifyPdfConfigured`, and `searchIndexFull` APIs. Rebuild a matching WASM package
containing the updated controller, then create a workspace with
`createNativeWorkspaceExporter`. Existing saved workspaces do not self-upgrade.
No extra JavaScript Markdown parser, native process, file access or network
service is introduced.

## Analyze, navigate, download

Open **Document Lab** and choose **Analyze document**. The panel displays native
word/character counts, exact source size, reading and speaking time estimates,
Flesch scores, structural inventory, outline and document findings. This is
separate from the lightweight editor's existing quick statistics. Readability
scores remain the engine's estimates, not language-independent measurements.

An explicit **Document settings → Markdown dialect** selects the same grammar
used by preview and publication, including definition-list and page-break
semantics. It requires the additive `documentStatsProfiled` and
`accessibilityAuditProfiled` bindings; an older engine fails explicitly rather
than analyzing a different dialect. Omitting the profile preserves the original
analysis calls and reports. Source byte and line totals still describe the exact
input, including comments that become print directives.

Outline buttons render the current revision when necessary and navigate to the
native heading ID **inside the sandboxed preview**. IDs are opaque values, never
CSS selectors or URLs; a heading cannot activate an identically named editor
control. Reports do not supply source spans, so no source line numbers are
invented. Missing preview headings produce a visible message.

**Audit accessibility** uses the selected Markdown dialect with
**engine-default PDF layout and resources**. It does not inspect this workspace's
configured paper, supplied fonts or image resources. Its findings are authoring assistance,
not certification of the exported PDF, PDF/UA conformance, or a complete
accessibility evaluation. The panel labels that distinction explicitly.

**Verify PDF layout** measures the PDF with this workspace's selected dialect,
page dimensions, margins, fonts, images, running content, pagination and typography.
The panel displays the measured page count, resolved and unresolved internal
links, and findings. Download the report to inspect each page's text runs and
coordinates. It uses the PDF export configuration and runs independently of
publication. Strict pagination errors reach the editor and retire the failed
report. Paper, font and image edits retire the previous layout report.
PDF/A and PDF/UA certification are outside this layout check. The action appears
when the embedded engine provides the complete configured verification binding.

## Search the complete document

Choose **Search document**, then enter text and choose **Find** or press Enter.
The worker builds the native full-content index for the captured source and
selected Markdown dialect. It includes headings and prose, code fences, table
cells, definitions, math and referenced notes. This action requires the
two-argument `searchIndexFull` binding and its matching full-content/profile
receipt. An older partial index is never used as a fallback.

Queries match literal, case-insensitive text; punctuation such as `a+b` or
`[example]` is ordinary text. Searches are explicit, with at most 256 UTF-16
code units per query. A result represents one matching content entry and shows
an excerpt around its first match. The panel displays at most 200 matching
entries and tells you when to refine a larger result set. **Download report
JSON** retains the complete admitted native index, including entries outside
the visible result set.

Result buttons navigate to the native location inside the current preview.
Content before the first heading goes to the document start; referenced notes
can navigate to their own native destinations. These IDs are not links, file
permissions or source offsets. Queries, excerpts and labels remain plain text.
Changing the query, closing the panel or replacing the preview retires any
pending navigation, so a late render cannot jump to an obsolete result.

Source edits, source-file replacement and committed dialect/settings changes
retire the index. Build a fresh index to search that revision. Saving a workspace
keeps its source, dialect, resources and reusable search code; derived indices,
queries, results and pending jobs are not saved.

**Download report JSON** downloads the original native report bytes, preserving
additive fields, full strings and every admitted row. Display is limited to the
first 200 headings and findings, with an explicit count when more are present.
Report text is inserted as text, not HTML. Long displayed strings are abbreviated
without changing the downloadable report. Source BOM, CRLF and non-BMP Unicode
are passed through the existing lossless source anchor.

## Cancellation and document identity

Analysis is explicit rather than triggered on every keystroke. It runs in the
same disposable worker slot as publication and settings preflight, independently
of the live-preview worker. Only one document operation occupies that slot; an
analysis never creates a fourth concurrent WASM instance or silently falls back
to the main-thread renderer.

**Cancel analysis**, closing the panel, Escape within the panel, source changes,
text composition and page suspension cancel or invalidate an unfinished report.
Applied settings invalidate completed reports. Source and settings are checked
again before displaying findings, navigating or downloading, including edits
made without an input event. A failed check leaves source, saved settings,
resources and render diagnostics unchanged. Retry is an explicit action.

**Save HTML** retains the editable workspace but strips the derived report panel
and transient controls. Reopening creates one empty Document Lab, not a saved
analysis job or misleading old report. Nothing is written to browser storage.
Older engines without report bindings still render/export; unsupported analysis
controls are absent. Engines exposing only one report show only that action.

Report admission is bounded to 8 MiB of UTF-8 JSON, 16,384 findings and 16,384
outline entries. Full-content search admits at most 4 MiB of UTF-8 source and
8 MiB of UTF-8 index JSON; its entry count is independently bounded. Other
analyses retain the workspace's 32 MiB source limit. Native
schemas, nonnegative safe integer counts, finite scores, UTF-8, MIME, response
identity and owned byte buffers are checked. Stats reports must describe the
admitted source byte length. Invalid reports fail explicitly rather than being
silently truncated. Worker startup and execution use the existing deadline.

## Verification

```sh
node --test --test-concurrency=1 wasm/native_workspace_analysis.test.mjs \
  wasm/native_workspace_search.test.mjs wasm/native_workspace_search_ui.test.mjs
python wasm/native_workspace_analysis_browser.py --chromium /path/to/chromium
python wasm/native_workspace_search_browser.py --chromium /path/to/chromium
```

The Node suites execute the production serialized worker/runtime in real Node
worker threads with explicit native ABI fixtures and an empty WASM module.
Search UI tests execute the shipped Document Lab function with explicit DOM
and native-boundary doubles. They cover literal matching, bounded results,
safe destinations, stale queries, same-length source edits, cancellation,
profile mismatch and late responses. The
Chromium probe uses the production controller, runtime and actual blob workers,
with an explicit fixture shell and native ABI/report doubles. It checks JSON
bytes, navigation isolation, cancellation, stale-source guards, resource/state
preservation, source import, save/reopen and the four existing publication paths.
The search probe additionally exercises full-index query behavior, referenced
note navigation, settings changes and offline saved-workspace reopening.
Synthetic composition and page-transition events test controller behavior, not
operating-system IME gestures or actual back-forward-cache restoration.

Both suites are integration/ownership evidence, **not native Rust analysis or
rebuilt-WASM acceptance**. Where managed browser policy blocks file navigation,
`--transport content` explicitly checks saved document bytes through content
injection. This is not proof of `file://` compatibility and does not bypass that
policy. Browser artifacts and a JSON receipt are retained in a new directory;
`--output` must name a nonexisting directory. The probe never downloads packages,
installs a browser, deletes artifacts, or enables GitHub Actions.
