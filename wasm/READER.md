# Semantic reading, search, and navigation

`./flow-reader` consumes the existing flow engine's `readingOrder` pages. It adds
native selectable HTML, literal document search, a heading inventory, and fenced
locations for navigating the measured Canvas or original Markdown. It never
parses Markdown or shapes text again. Both synchronous and worker sessions work.

```js
import { readFlowDocument, FlowReaderView, sourceSpanToUtf16 }
  from "@franken-suite/franken-markdown/flow-reader";

const document = await readFlowDocument(session, { token: session.token });
const reader = new FlowReaderView(readingContainer);
reader.render(document);
const results = document.find("measured text", { asciiCaseInsensitive: true });
if (results.matches.length) {
  const match = results.matches[0];
  reader.selectMatch(match); // ordinary browser Copy now copies the selected text
  const location = document.locate(match.nodeIndex);
  viewport.scrollTop = location.bounds.y; // host owns scrolling and repainting
  // Use the ORIGINAL SOURCE matching document.token.revision, not reading text.
  const range = sourceSpanToUtf16(authoritativeSource, location.enclosingSourceSpan);
  // This selects an enclosing Markdown block, NOT the precise matched phrase.
  sourceEditor.setSelectionRange(range.start, range.end);
}
reader.dispose(); // session remains owned by the host
```

## Meaning and fidelity

Reading text is unsplit logical text from the native engine, so a search can cross
a visual line wrap or an inline style boundary without joining guessed glyph
fragments. Owned prose, heading, list, quote and cell text use
`white-space: pre-wrap`, retaining AST hard breaks and repeated spaces in native selection and
Copy, including around inline math/style/link spans. Code keeps its existing
pre/code whitespace policy. Search is literal and non-overlapping,
within each semantic leaf; it does not span different paragraphs or table cells.
An empty query yields no results. Case-sensitive matching is the default. Optional
ASCII case-insensitivity folds only A-Z, preserving every UTF-16 offset; it is not
Unicode case folding, locale-sensitive search, normalization, or regular expressions.

Container transcripts summarize their children and are not rendered/searched a
second time. This prevents duplicated table content. The plain `document.text`
joins nonempty leaves with blank lines; it is a transcript, not Markdown export.
Headings retain their supplied levels. Code uses pre/code, quotes use blockquote,
and tables use real rows/cells/header cells. Merged HTML table cells retain
their authored column span. Each merged cell contributes one searchable leaf,
and subsequent cells retain their own inline styles and links. Consecutive standalone table rows
are grouped by enclosing source span within their owning list item. Current
native list ownership produces real ol/ul/li structures, including nested lists
and continuation blocks; older pages without ownership retain generic list roles.
Neither path guesses list structure from pixels or reparses Markdown. Inline
formatting and link ranges come directly from the flow projection. Bold,
italic, code and strike compose as strong/em/code/s elements, including headings,
quotes, task items and table cells. Image descriptions remain text figures, not
auto-loaded images; links enclosing images are retained even for empty alt text.

GFM+ glossaries expose real `dl`, `dt`, and `dd` elements in the reader.
Term aliases and alternate definitions keep their source order. Multiple figures
from one definition share one `dd`. An authored empty description separates
adjacent term groups without drawing a blank line. Each reading node retains its selectable
text and source location. The optional `definitionPart` field identifies its
list, part index and kind. Older producers and ordinary CommonMark paragraphs
continue to render without glossary grouping.

Display formulas use a `math` leaf whose text is the exact TeX source retained by
the native engine. The DOM exposes `role="math"` with selectable, whitespace-
preserving plain text; it does not parse HTML, TeX or MathML. Search and ordinary
Copy preserve the source characters, and navigation retains the enclosing
Markdown byte span. Successful vector typesetting and literal native fallbacks
use the same semantic source contract. Math nodes cannot carry children, inline
style/link ranges or image links, and consume the ordinary reading limits.
The Canvas presents the actual typeset contours separately. This source-based
math role is not a promise of spoken-math synthesis or symbolic navigation.

Inline formulas retain their exact TeX inside the parent's continuous reading
text. A supplied `inlineRuns[].math` value of `"inline"` or `"display"` identifies
the engine style, not a new paragraph or a source-byte mapping. The DOM wraps that
range in a whitespace-preserving `span[role="math"]`, inside its existing style
and host-controlled link wrappers. A selection or search can cross prose, formula,
emphasis and link boundaries without dropping TeX or inserting extra separators.
Unsupported formulas keep the same source semantics as successfully drawn ones.
Literal code receives no inferred math annotation. Missing/null math metadata
keeps ordinary text; an unknown value rejects the complete reading snapshot.

The semantic surface is intentionally separate from the Canvas ink. Browser DOM
text is selectable and exposes real heading/table/list semantics; it is not a
promise of font or wrapping parity with the bundled Canvas shaper, a complete
accessibility conformance certification, or a rich-text editing surface.

## Inline coordinates and host-controlled links

Reading pages add `inlineRuns` with `startByte`/`endByte` in the node's unsplit
reading text, composable boolean `style`, and a nullable `link`. They are NOT
Markdown source ranges or Canvas-fragment offsets. Native serialization binds
these runs to the exact projected block/cell that produced the reading geometry,
including the four-byte task-marker prefix. The JavaScript admission pass
validates ordered nonempty scalar-boundary ranges and adds `startUtf16`/`endUtf16`
in a single forward scan. Missing metadata in older schema-v1 pages stays plain.
Malformed metadata rejects the complete snapshot rather than silently degrading.
The optional `math` annotation uses these same validated ranges and budgets;
neither its content nor a link target is parsed as HTML or TeX by the reader.

For local heading links, `document.locateFragment(target)` accepts the engine's
canonical `anchorId` and its optional GitHub-style `anchorAlias`. For example,
an authored `#a--b` can address the heading “A — B” even when an earlier
“A B” heading makes its emitted ID `a-b-2`. Exact IDs take precedence across
the whole document. Aliases share the reading snapshot's anchor retention limit.
Source ranges, link text and the original Markdown stay available after navigation.

A link retains `target` for diagnostics and `activeTarget` for conservative scheme
filtering (fragment/relative references and HTTP(S)/mailto, with controls and
backslashes refused). `activeTarget: null` is inert. This filter is NOT host
permission, resource confinement, URL resolution, or a network authorization.
The JS boundary independently checks any claimed active target against that policy.

Links are inert by default. Hosts may opt into primary-click and Enter activation:

```js
const reader = new FlowReaderView(readingContainer, {
  onLink({ target, location, startUtf16, endUtf16 }) {
    // Host-defined code: fence any unsubmitted editor changes, resolve the URL
    // against the document's authorized base, then apply navigation policy.
    host.requestNavigation({ target, location, startUtf16, endUtf16 });
  }
});
```

An enabled link is one focusable `a[role=link]` without `href`, regardless of
adjacent style transitions. The target never enters a DOM attribute. Blocked
links remain ordinary formatted text. Linked image callbacks have null text
ranges and an enclosing image location; descriptions never trigger image loads.
Modified/middle clicks, repeated Enter, stale source/layout sessions, detached
links and changed labels do not call the host. No keyboard handler is installed
outside the link itself, and no browser navigation is implicit. Hosts own callback
exceptions, async error handling, and authorization at the moment of the action.
The live demo follows engine-owned heading targets inside its current document.
For an absolute HTTP(S), `mailto:` or `tel:` destination, selecting the link shows
its complete canonical URL and a separate **Open website**, **Open email app** or
**Open phone app** button. Selection never opens a URL or loads a resource. The
button checks the exact displayed snapshot and current editor source again, then
calls the host opener with `_blank` and `noopener,noreferrer`. Browser popup or
external-application policies still apply. The original Markdown stays unchanged.

`createReadingControls`, `createCanvasNavigationControls` and
`createBookPreviewControls` accept an optional host-owned `externalLink` binding:

```js
externalLink: {
  panel: document.querySelector("#external-link-panel"),
  destination: document.querySelector("#external-link-destination"), // text only
  button: document.querySelector("#external-link-open"), // native button
  openWindow: (...args) => window.open(...args),
}
```

Omitting this binding retains inert external links. The shared helper never uses
an ambient opener, assigns `href`, resolves relative URLs or fetches a target.
Its scheme and size checks reject unsafe schemes, control characters, malformed
Unicode and encoded controls/backslashes. Source edits, document replacement,
unavailable previews and disposal revoke the offered action; a new link must be
selected after revocation. Internal navigation retains its existing resolver.
Hosts own these controls and the opener callback, including their surrounding
presentation and any additional navigation policy.

## Parser-owned lists and continuation blocks

Every current native reading root carries `listPath`, an outermost-first array
of enclosing AST items. Each frame contains a snapshot-local decimal `listId`,
`ordered`, exact decimal starting ordinal `start`, zero-based `itemIndex`, and
nullable boolean `task`. The projection captures this once while walking the
shared AST. Continuation paragraphs, headings, quotes, code, table rows and image
fragments retain the same ownership; table cells inherit their row instead of
repeating the ancestry. Native callers can borrow `list_path_for_block`.

A list item begins with exactly one `list-item` reading block, including an empty
block for empty or code-first items. Following blocks remain inside that item
until the supplied ancestry changes. Distinct lists retain distinct identities
even when they share a top-level Markdown span or use the same bullet type.
The browser validates leading blocks, parent continuity, consecutive item
positions, unchanged metadata and non-reuse of closed list IDs across the
complete paged snapshot before publishing anything. Missing ancestors, duplicate
item markers, foreign parents or a late malformed page reject the whole snapshot.

The reader builds real nested ol/ul/li elements and preserves the order of all
blocks inside each item. Ordered starts and item values use native HTML counters
when representable; larger ordinals are displayed as exact decimal text rather
than rounded through JavaScript Number or wrapped by an HTML counter. Task items
have one disabled native checkbox with their supplied checked state. This is
read-only: no task toggling, source mutation or new Tab stop is introduced.
The original `[x]`/`[ ]` reading transcript stays visible and searchable unchanged,
so existing UTF-16 matches, native Copy and source-navigation spans remain valid.

Raw pages may omit `listPath` for legacy producers. Admitted entries expose null
for that unknown legacy ownership, versus an empty array for known outside-list
blocks. Legacy snapshots retain generic list roles without invented numbering or
nesting. A snapshot cannot mix legacy and structured root ownership. IDs are
local to the captured source snapshot, never persistent editor identifiers; the
existing source/layout and session-identity fences still apply.

## Revision and resource safety

All pages are collected under one captured source/layout token. A changed token,
malformed page, invalid structure, or exceeded budget rejects the whole snapshot.
No partial new tree is published. Root AND descendant nodes count toward the
10,000-node default; depth is at most 64 below a root and all retained transcripts
including container summaries total at most 1,048,576 UTF-16 units. Inline metadata
adds independent limits of 50,000 runs and 1,048,576 UTF-16 units for link strings
(counting both retained and active targets) across all pages and descendants.
`maxInlineRuns` and `maxLinkUnits` expose these limits. List ancestry has a separate
50,000-entry ceiling, counting repeated ancestors on every root; `maxListEntries`
can lower it, and the existing `maxDepth` also caps path depth. The document
reports `listEntryCount`. All limits may only be lowered. The additional flat
transcript adds at most two separators per node; DOM elements add bounded
structural overhead, not exact browser memory accounting.

Native projection shares immutable list paths among an item's emitted blocks.
A separate preallocation charge for item ancestry is bounded by
`FlowDisplayLimits.max_output_bytes`; the existing source, AST and text-output
budgets still apply. This structural charge is not a total allocator/heap ceiling.
Search retains at most 1,000 matches and truthfully signals extra matches with
`truncated`; the query limit is 1,024 UTF-16 units. These are bounded full-document
snapshots, not a spatial index or constant-time large-document search.

Documents are bound to their actual session, not just numeric-looking tokens.
Search matches are genuine objects issued by that document; matches from another
session, forged matches and stale matches cannot select DOM text. After an edit,
reflow or image-dimension update, read a fresh snapshot before navigating bounds.
The last successfully published DOM may remain readable while a replacement is
pending or rejected, but stale navigation/search/selection methods refuse it.
Rendering the SAME snapshot is a no-op that preserves native browser selection.

AbortSignal cancels only the public reading wait, never the worker RPC. Late
rejections are observed. Hosts should serialize reading requests and bound their
own retry policy; this API does not kill workers or imply rollback. The native
wire/page limits and worker backpressure remain separate safeguards.

No innerHTML, href/src, remote URL, copied event attribute, or clipboard write is
used. All text becomes Text nodes. The host owns navigation, source validation,
container placement, CSS, and lifecycle. `clear`/`dispose` remove only the reader's
container children. Do not edit those children behind its back: selection checks
the identities, contents and order of every Text segment in the selected leaf.
Changed, inserted, removed or reordered text refuses selection rather than copying
an unrelated string. A match crossing styled spans still uses one native Range.
Replacing or disposing the view removes its old link listeners.

`sourceSpanToUtf16` converts UTF-8 byte boundaries to JavaScript indices without
splitting a scalar or silently replacing malformed Unicode. The host MUST use
source from the same revision. Spans are enclosing original Markdown blocks, not
exact inline offsets and not stable identities across edits.

## Tests

```sh
node --test wasm/flow_reading.test.mjs
python wasm/tests/run_flow_reader.py --chromium /usr/bin/chromium
```

The Node tests exercise the real admission/search/mapping implementation with
explicit native-wire/session doubles. Browser tests exercise actual semantic DOM,
inert hostile-looking text, native Range selection, revision fences and disposal
in Chromium without network requests. They do not prove generated Rust/WASM
integration or replace assistive-technology testing. Use the matching built flow
package to verify the complete native engine and worker path.

## Live preview controls

The assembled `demo/flow-canvas.html` includes a semantic reader, literal Find,
previous/next matches, a heading selector, and **Show enclosing source**. Search
matches use native browser selection for ordinary Copy. Heading/match navigation
also scrolls the measured Canvas to the corresponding block. The source button
selects the actual enclosing Markdown block after lossless UTF-8/UTF-16 conversion;
it does not replace source or claim exact inline reverse mapping.

The controller collects reading geometry and paints under the same captured
layout token. Scrolling/height-only changes reuse that snapshot, preserving the
DOM and browser selection. Reflow, source changes and image-dimension changes
require a fresh reading snapshot; late image/read races cannot mix old semantic
bounds with newer pixels. The optional `readDocument` callback is checked against
the actual session, not merely a coincident revision token.

Navigation also compares the current textarea value with the successfully applied
source. Even an edit that has not yet reached the animation-frame update makes
old source navigation fail closed. Rejected source edits retain the old readable
surface but pause navigation. Restart/disposal revoke prior documents and remove
control listeners. No page-wide keyboard shortcuts or clipboard permissions are
installed; Enter/Shift+Enter is handled only in the search field.

A reading limit/format failure disables the semantic controls for that layout,
not otherwise valid Canvas rendering. It is reported separately as `readingError`
and not retried on every scroll; a new source/layout can recover. The host remains
responsible for limiting worker I/O and for assistive-technology acceptance tests.

Additional checks:

```sh
node --test wasm/tests/flow_preview_reading.test.mjs wasm/flow_reader_package.test.mjs
tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext wasm/flow_reader_types_test.mts
```

The Chromium runner also exercises the actual demo HTML controls and controller,
using explicit native-session and Canvas doubles. It checks native selection,
heading navigation, unsubmitted-source fences, scroll reuse, reader-limit recovery,
and teardown. This remains separate from the complete generated-WASM demo gate.

## Styled reader regression checks

```sh
node --test wasm/flow_reading_inline.test.mjs
python wasm/tests/run_flow_reader_inline.py --chromium /usr/bin/chromium
tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext wasm/flow_reader_inline_types_test.mts
rch exec -- cargo test --no-default-features --lib dep_invalidation::browser::wire::reading_inline::tests
```

The focused Chromium runner executes the eight existing reader DOM regressions
plus twelve styled-text/link/selection cases using the actual reader modules;
all network requests are blocked. Nine Node cases cover the real admission path,
including UTF-8/UTF-16 conversion, immutable metadata, forbidden activation,
malformed ranges, legacy pages and cross-page budgets. The type test checks
read-only metadata and the callback contract. These browser/Node checks use
explicit native-wire session doubles, not generated-WASM execution evidence.

The native inline tests cover serialized metadata and actual BrowserFlowSession
paging. They were added but not executed in the authoring environment because
cargo, rustc and rch are unavailable. Build and test the matching native/WASM
package before claiming complete engine-to-browser integration or accessibility
conformance. The reading payload is larger, and the unchanged 16 MiB wire limit
can require smaller direct readingOrder pages for heavily linked documents.

## List ownership regression checks

```sh
node --test wasm/flow_reading_lists.test.mjs
python wasm/tests/run_flow_reader_lists.py --chromium /usr/bin/chromium
tsc --noEmit --strict --target ES2022 --module NodeNext --moduleResolution NodeNext wasm/flow_reader_lists_types_test.mts
rch exec -- cargo test --no-default-features --lib flow_display::lists::tests
rch exec -- cargo test --no-default-features --lib dep_invalidation::browser::wire::reading_inline::tests
```

The list implementation was checked with 14 new Node cases and 22 real Chromium
cases (14 new plus eight original reader regressions), along with the strict
TypeScript contract and JavaScript syntax checks. These exercise production
JavaScript with explicit native-wire session doubles, including 520-root paged
ownership, nested mixed lists, continuation blocks, empty/code-first items,
readonly tasks, exact ordinals, hostile text and cross-style native Copy.

Five Rust projection tests and one additional native wire test were added for
list ownership, determinism and structural budgets. They were not executed in
the authoring environment: cargo, rustc, rch and dsr are unavailable. Native
compilation, full repository gates and generated-WASM integration remain separate
verification requirements; the browser checks do not stand in for them.
