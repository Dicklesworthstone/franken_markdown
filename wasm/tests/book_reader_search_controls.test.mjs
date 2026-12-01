// Production source host, collection, search engine, index admission and preview
// controller. DOM and native-worker outputs are explicit doubles, not WASM proof.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createBookCollection } from "../demo/book_collection.mjs";
import { createBookControls } from "../demo/book_controls.mjs";
import { createBookPreviewControls } from "../demo/book_preview_controls.mjs";
import { createBookReaderSearchControls } from "../demo/book_reader_search_controls.mjs";
import { createBookSearchEngine } from "../book_search_engine.mjs";

const tick = () => new Promise(resolve => setImmediate(resolve));
function gate() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
class Element extends EventTarget {
  value = ""; checked = false; disabled = false; children = []; attributes = new Map();
  contentWindow = {}; selectionStart = 1; selectionEnd = 3; scrollTop = 7;
  setAttribute(name, value) { this.attributes.set(name, value); }
  removeAttribute(name) { this.attributes.delete(name); }
  replaceChildren(...children) { this.children = children; }
  append(...children) { this.children.push(...children); }
  focus() { this.focused = true; }
  setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
  fire(type, fields = {}) { const event = Object.assign(new Event(type, { cancelable: true }), fields); this.dispatchEvent(event); return event; }
}
const ids = [...readFileSync(new URL("../demo/book.html", import.meta.url), "utf8").matchAll(/id="([^"]+)"/g)].map(m => m[1]);
const files = [{ path: "guide/start.md", source: "# Start\n\nRead {{#include ../shared.txt}}." },
  { path: "next.md", source: "# Next\n\nCode and a note." }];
const chapter = (source, page, title, entries) => ({ source, page, title, index: { schema: "fmd-search-index-v1", entries } });
const entry = (anchor, text, kind = "paragraph") => ({ kind, anchor, text });
const index = () => ({ schema: "fmd-book-search-index-v1", chapters: [
  chapter("guide/start.md", "guide__start.html", "Start", [
    entry("start", "Launch included phrase safely."),
    entry("same-2", "Searchable duplicate heading café 😀.", "heading"),
    entry("same-2", "<img src=x onerror=alert(1)> is text.", "code"),
  ]),
  chapter("next.md", "next.html", "Next", [
    entry("next", "Launch table option timeout 30", "table"),
    entry("math", "Launch E = mc^2", "math"),
    entry("fn-cite", "Launch referenced footnote body."),
  ]),
] });
const encoded = value => new TextEncoder().encode(JSON.stringify(value));
const output = (value = index()) => ({ format: "book-search-index", bytes: encoded(value) });
function setup(t, { engine, captureEdit = false } = {}) {
  const el = Object.fromEntries(ids.map(id => [id, new Element()]));
  const root = { querySelector: query => el[query.slice(1)], createElement: () => new Element() };
  const collection = createBookCollection();
  collection.append({ chapters: files, includeSources: [{ path: "shared.txt", source: "included phrase" }], images: [] });
  collection.configure({ ...collection.options, profile: "commonmark-gfm" });
  const controls = createBookControls({ root, collection,
    worker: { cancel() {}, dispose() {}, render() { throw new Error("Search must not publish a book"); } } });
  const jobs = [], previewJobs = [];
  let cancels = 0, disposed = false, serial = 0, nonce = 0;
  const worker = {
    render(f, format, options) { const job = { ...gate(), files: f, format, options }; jobs.push(job); return job.promise; },
    cancel() { cancels++; }, dispose() { disposed = true; },
  };
  const preview = createBookPreviewControls({ root, controls, collection,
    worker: { supportsChapterPreview: true, cancel() {}, dispose() {},
      render(f, format, options, request) {
        const job = { ...gate(), files: f, format, options, request }; previewJobs.push(job); return job.promise;
      } },
    window: new EventTarget(),
    timers: { setTimeout() { return ++serial; }, clearTimeout() {} },
    crypto: { getRandomValues(bytes) { bytes.fill(++nonce); return bytes; } },
  });
  const navigations = [];
  const search = createBookReaderSearchControls({ root, controls, collection, worker, engine,
    onNavigate: (...args) => { navigations.push(args[0]); return preview.openDestination(...args); } });
  if (captureEdit) el["chapter-source"].value += "\n\nUnsent edit captured once.";
  t.after(() => { search.dispose(); preview.dispose(); controls.dispose(); collection.dispose(); });
  const query = value => { el["reader-search-query"].value = value; el["reader-search-query"].fire("input"); };
  const resultButtons = () => el["reader-search-results"].children.map(li => li.children[0]);
  const finishPreview = (job = previewJobs.at(-1)) => {
    const selected = job.request.selectedChapter;
    job.resolve({ format: "book-chapter-preview", selectedChapter: selected, previewMode: "native-chapter",
      bytes: encoded({ schema: "fmd-book-chapter-preview-v1", selected,
        pages: index().chapters.map(c => ({ path: c.page, source: c.source, title: c.title })),
        html: '<h1 id="start">Start</h1><h2 id="same-2">Duplicate</h2><p id="fn-cite">Note</p><div id="math">Math</div>' }) });
  };
  return { el, controls, collection, search, jobs, previewJobs, navigations, query, resultButtons, finishPreview,
    get cancels() { return cancels; }, get disposed() { return disposed; } };
}
async function searched(h, query, payload = index()) {
  h.query(query); const pending = h.search.search(); await tick();
  if (h.jobs.at(-1) && h.el["reader-search-run"].disabled) h.jobs.at(-1).resolve(output(payload));
  await pending; await h.search.whenIdle();
}

test("rendered search captures real source settings/includes once and searches all logical chapter sections", async t => {
  const h = setup(t, { captureEdit: true });
  const before = h.el["chapter-source"].value, selection = [h.el["chapter-source"].selectionStart, h.el["chapter-source"].selectionEnd];
  await searched(h, "launch");
  assert.equal(h.jobs.length, 1); assert.equal(h.jobs[0].format, "search-index");
  assert.deepEqual(h.jobs[0].files.map(f => f.path), ["guide/start.md", "next.md"]);
  assert.equal(h.jobs[0].files[0].source, before);
  assert.deepEqual(h.jobs[0].options, { profile: "commonmark-gfm", expandIncludes: undefined,
    includeSources: [{ path: "shared.txt", source: "included phrase" }] });
  assert.equal(h.resultButtons().length, 4); assert.match(h.el["reader-search-status"].textContent, /4 matching sections/);
  assert.equal(h.el["chapter-source"].value, before);
  assert.deepEqual([h.el["chapter-source"].selectionStart, h.el["chapter-source"].selectionEnd], selection);
  assert.equal(h.previewJobs.length, 0);
  await searched(h, '"included phrase" path:guide/');
  assert.equal(h.jobs.length, 1); assert.equal(h.resultButtons().length, 1);
  await searched(h, "launch -footnote title:Next");
  assert.equal(h.jobs.length, 1); assert.equal(h.resultButtons().length, 2);
});
test("native duplicate and footnote destinations survive real no-op source recapture during preview navigation", async t => {
  const h = setup(t); await searched(h, "footnote");
  const checkpoint = h.controls.checkpoint(), before = h.el["chapter-source"].value;
  h.resultButtons()[0].fire("click"); await tick();
  assert.deepEqual(h.navigations, [{ source: "next.md", path: "next.html", fragment: "fn-cite" }]);
  assert.equal(h.previewJobs[0].request.selectedChapter, 1);
  assert.equal(h.controls.checkpoint(), checkpoint);
  h.finishPreview(); await tick();
  assert.match(h.el["reader-search-status"].textContent, /Opened the matching chapter section/);
  assert.equal(h.el["preview-pages"].value, "1"); assert.equal(h.el["chapter-source"].value, before);
  await searched(h, "café");
  h.resultButtons()[0].fire("click"); await tick();
  assert.equal(h.navigations.at(-1).fragment, "same-2");
  h.finishPreview(); await tick();
  assert.equal(h.el["preview-pages"].value, "0");
});
test("result labels and source text stay inert and large result sets paginate without new indexing", async t => {
  const h = setup(t), value = index();
  value.chapters[0].title = "<img onerror=evil()> Book";
  value.chapters[0].index.entries = Array.from({ length: 230 }, (_, i) => entry("part-" + i, "needle " + i));
  await searched(h, "needle", value);
  assert.equal(h.resultButtons().length, 25);
  assert.match(h.resultButtons()[0].textContent, /<img onerror/);
  assert.equal(h.resultButtons()[0].children.length, 0);
  assert.match(h.el["reader-search-status"].textContent, /230 matching sections.*best 200/);
  h.el["reader-search-next"].fire("click"); assert.equal(h.el["reader-search-results"].start, 26);
  h.el["reader-search-previous"].fire("click"); assert.equal(h.el["reader-search-results"].start, 1);
  assert.equal(h.jobs.length, 1);
});
test("a changed query during indexing keeps only the current book index, never earlier query results", async t => {
  const h = setup(t); h.query("launch");
  const pending = h.search.search(); await tick();
  h.query("footnote"); h.jobs[0].resolve(output()); await pending; await h.search.whenIdle();
  assert.equal(h.resultButtons().length, 0);
  await h.search.search(); assert.equal(h.resultButtons().length, 1); assert.equal(h.jobs.length, 1);
});
test("cancel during index I/O keeps the physical worker slot until settlement and ignores the late index", async t => {
  const h = setup(t); h.query("launch");
  const old = h.search.search(); await tick();
  h.el["reader-search-cancel"].fire("click");
  const waiting = h.search.search();
  assert.equal(h.jobs.length, 1); assert.equal(h.el["reader-search-run"].disabled, true);
  h.jobs[0].resolve(output()); await old; await waiting;
  assert.equal(h.resultButtons().length, 0); assert.equal(h.el["reader-search-run"].disabled, false);
  const fresh = h.search.search(); await tick(); assert.equal(h.jobs.length, 2);
  h.jobs[1].resolve(output()); await fresh; assert.equal(h.resultButtons().length, 4);
});
test("source edits, role changes, settings, resource revocation and suspension revoke detached results", async t => {
  const revocations = [
    h => { h.el["chapter-source"].value += "\nedit"; h.el["chapter-source"].fire("input"); },
    h => { h.el["source-role"].value = "include"; h.el["source-role"].fire("change"); },
    h => { h.el["font-scale"].value = "1.2"; h.el["font-scale"].fire("change"); },
    h => h.collection.revokeImages(),
    h => h.search.suspend(),
    h => h.search.dispose(),
  ];
  for (const revoke of revocations) {
    const h = setup(t); await searched(h, "footnote"); const detached = h.resultButtons()[0];
    revoke(h); detached.fire("click"); await tick();
    assert.equal(h.navigations.length, 0); assert.equal(h.previewJobs.length, 0);
    assert.equal(h.resultButtons().length, 0);
  }
});
test("silent source/settings changes fail the current checkpoint before any result navigation", async t => {
  for (const field of ["chapter-source", "chapter-path", "source-role", "font-scale"]) {
    const h = setup(t); await searched(h, "footnote");
    h.el[field].value += "changed";
    h.resultButtons()[0].fire("click"); await tick();
    assert.equal(h.navigations.length, 0); assert.match(h.el["reader-search-status"].textContent, /STALE_SOURCE/);
  }
});
test("query changes and cancellation while a chapter render is pending cannot display the old selection", async t => {
  for (const action of ["query", "cancel"]) {
    const h = setup(t); await searched(h, "footnote");
    h.resultButtons()[0].fire("click"); await tick();
    if (action === "query") h.query("launch"); else h.el["reader-search-cancel"].fire("click");
    h.finishPreview(); await tick();
    assert.match(h.el["preview-frame"].srcdoc, /Build a preview/);
    assert.doesNotMatch(h.el["reader-search-status"].textContent, /Opened/);
  }
});
test("ordinary keyboard Enter searches; IME, repeat and modified Enter do not build an index", async t => {
  const h = setup(t); h.query("launch");
  for (const fields of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { ctrlKey: true }, { altKey: true }])
    h.el["reader-search-query"].fire("keydown", { key: "Enter", ...fields });
  h.el["reader-search-query"].fire("compositionstart");
  h.el["reader-search-query"].fire("keydown", { key: "Enter" });
  await tick(); assert.equal(h.jobs.length, 0);
  h.el["reader-search-query"].fire("compositionend");
  const event = h.el["reader-search-query"].fire("keydown", { key: "Enter" });
  await tick(); assert.equal(event.defaultPrevented, true); assert.equal(h.jobs.length, 1);
  h.jobs[0].resolve(output()); await h.search.whenIdle(); assert.equal(h.resultButtons().length, 4);
  h.search.focus(); assert.equal(h.el["reader-search-panel"].open, true); assert.equal(h.el["reader-search-query"].focused, true);
});
test("source composition fences both indexing and stale result activation", async t => {
  const h = setup(t); await searched(h, "launch"); const detached = h.resultButtons()[0];
  h.el["chapter-source"].fire("compositionstart");
  detached.fire("click"); await h.search.search();
  assert.equal(h.navigations.length, 0); assert.equal(h.jobs.length, 1);
  assert.equal(h.el["reader-search-run"].disabled, true);
});
test("cooperative query cancellation prevents stale results from replacing a later query", async t => {
  const real = createBookSearchEngine(), paused = gate(); let first = true;
  const h = setup(t, { engine: { ...real, async search(rows, query, options) {
    if (first) { first = false; await paused.promise; }
    return real.search(rows, query, options);
  } } });
  h.query("launch"); const old = h.search.search(); await tick(); h.jobs[0].resolve(output()); await tick();
  h.query("footnote"); const next = h.search.search(); await next;
  paused.resolve(); await old;
  assert.equal(h.resultButtons().length, 1);
  assert.match(h.el["reader-search-status"].textContent, /1 matching sections/);
});
test("invalid syntax and foreign native index captures fail without fallback or unsafe navigation", async t => {
  const h = setup(t); h.query('"unclosed');
  await h.search.search(); assert.equal(h.jobs.length, 0);
  h.query("launch"); const work = h.search.search(); await tick();
  const value = index(); value.chapters[0].source = "foreign.md";
  h.jobs[0].resolve(output(value)); await work;
  assert.equal(h.resultButtons().length, 0); assert.equal(h.previewJobs.length, 0);
  assert.match(h.el["reader-search-status"].textContent, /INVALID_BOOK_SEARCH_INDEX/);
});

test("the latest explicit query during indexing owns the shared scan and navigation", async t => {
  const real = createBookSearchEngine(), scans = [];
  const h = setup(t, { engine: { ...real, search(rows, query, options) {
    scans.push(query); return real.search(rows, query, options);
  } } });
  h.query("launch"); const pending = h.search.search(); await tick();
  h.query("included"); assert.equal(h.el["reader-search-run"].disabled, false);
  h.el["reader-search-run"].fire("click");
  h.query("footnote"); h.el["reader-search-query"].fire("keydown", { key: "Enter" });
  assert.equal(h.el["reader-search-run"].disabled, true);
  assert.equal(h.search.search(), pending);
  h.jobs[0].resolve(output()); await pending; await h.search.whenIdle();
  assert.equal(h.jobs.length, 1); assert.deepEqual(scans, ["footnote"]);
  assert.equal(h.resultButtons().length, 1);
  h.resultButtons()[0].fire("click"); await tick();
  assert.equal(h.navigations[0].fragment, "fn-cite");
  h.finishPreview(); await tick();
});

test("query edits, source changes, cancel and suspend revoke a replacement submission", async t => {
  for (const revoke of [h => h.query("unsubmitted"), h => h.el["chapter-source"].fire("input"),
    h => h.el["reader-search-cancel"].fire("click"), h => h.search.suspend()]) {
    const h = setup(t);
    h.query("launch"); const pending = h.search.search(); await tick();
    h.query("footnote"); h.el["reader-search-query"].fire("keydown", { key: "Enter" });
    revoke(h);
    h.jobs[0].resolve(output()); await pending; await h.search.whenIdle();
    assert.equal(h.resultButtons().length, 0); assert.equal(h.jobs.length, 1);
  }
});

test("index errors reach the latest submission and a retry builds a fresh index", async t => {
  const h = setup(t);
  h.query("launch"); const pending = h.search.search(); await tick();
  h.query("footnote"); h.el["reader-search-run"].fire("click");
  h.jobs[0].reject(Object.assign(new Error("Index refused"), { code: "INDEX_REFUSED" }));
  await pending; await h.search.whenIdle();
  assert.match(h.el["reader-search-status"].textContent, /INDEX_REFUSED/);
  assert.equal(h.el["reader-search-run"].disabled, false);
  await searched(h, "footnote");
  assert.equal(h.jobs.length, 2); assert.equal(h.resultButtons().length, 1);
});
