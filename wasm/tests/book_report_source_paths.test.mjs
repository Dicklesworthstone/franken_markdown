// Production report readers, retained sessions and worker transport. Native
// doubles emit fixed canonical paths already admitted by Rust's source_path;
// these tests do not claim execution of generated WASM or publication rendering.
import assert from "node:assert/strict";
import test from "node:test";
import { createBookBindings, parseBookLinkReport } from "../book_session.mjs";
import { parseBookSearchIndex, admittedBookSearchIndex } from "../book_search_index.mjs";
import { bookDiagnosticSelections, parseBookSourceDiagnosticsReport } from "../book_source_diagnostics.mjs";
import { canonicalBookPdfVerificationPaths } from "../book_pdf_verification.mjs";
import { createBookWorkerClient, installBookWorker } from "../book_worker.mjs";

const paths = ["guide/chapter.md", "東京/%2e%2e.md"];
const aliases = ["./guide\\draft/../chapter.md", "東京//./%2e%2e.md"];
const files = aliases.map((path, index) => ({ path, source: index ? "# 東京" : "# Chapter 😀" }));
const encode = value => new TextEncoder().encode(JSON.stringify(value));
const size = source => new TextEncoder().encode(source).length;
const search = (names = paths) => ({ schema: "fmd-book-search-index-v1", chapters: names.map((source, i) => ({
  source, page: "chapter" + i + ".html", title: "Chapter " + i,
  index: { schema: "fmd-search-index-v1", entries: [{ kind: "paragraph", anchor: "", text: "Source text" }] },
})) });
const links = (names = paths) => ({ schema: "fmd-book-link-report-v1", scope: "expanded-html-navigation",
  chapters: names.map(path => ({ path, checked: 0, external: 0, unchecked: 0, findings: [] })) });
const diagnostics = (names = paths) => ({ schema: "fmd-book-source-diagnostics-v1", coordinateSpace: "expanded_chapter",
  chapters: names.map(path => ({ path, sourceBytes: 32, diagnostics: [] })),
  summary: { chapters: names.length, diagnostics: 0 } });

function native() {
  const state = { paths: [], freed: 0, search: search(), links: links(), diagnostics: diagnostics() };
  class Book {
    constructor(submitted, sources) {
      state.paths.push([...submitted]);
      this.chapterCount = submitted.length;
      this.sourceLength = sources.reduce((n, source) => n + size(source), 0);
    }
    setMetadata() {} setCustomCss() {} setTheme() {} setNavigation() {}
    searchIndex() { return JSON.stringify(state.search); }
    validateLinks() { return JSON.stringify(state.links); }
    sourceDiagnostics() { return JSON.stringify(state.diagnostics); }
    free() { state.freed++; }
  }
  return { state, api: createBookBindings(async () => Book) };
}

test("search, link and diagnostic readers match native canonical chapter identity", () => {
  assert.deepEqual(canonicalBookPdfVerificationPaths(aliases), paths);
  const index = parseBookSearchIndex(encode(search()), aliases);
  assert.deepEqual(index.chapters.map(chapter => chapter.source), paths);
  assert.equal(admittedBookSearchIndex(index, aliases), index);
  assert.deepEqual(parseBookLinkReport(encode(links()), aliases).chapters.map(chapter => chapter.path), paths);
  assert.deepEqual(parseBookSourceDiagnosticsReport(encode(diagnostics()), aliases).chapters.map(chapter => chapter.path), paths);
  assert.deepEqual(files.map(file => file.path), aliases, "report admission must not rename source captures");
});

test("one-shot and retained search accept native normalization without rewriting source requests", async () => {
  const { api, state } = native();
  const result = await api.buildBookSearchIndex(files);
  assert.deepEqual(parseBookSearchIndex(result.bytes, aliases), search());
  const session = await api.createBook(files);
  try {
    assert.deepEqual(parseBookSearchIndex(session.searchIndex().bytes, aliases), search());
    assert.deepEqual(parseBookLinkReport(session.validateLinks().bytes, aliases).chapters.map(chapter => chapter.path), paths);
    assert.deepEqual(parseBookSourceDiagnosticsReport(session.sourceDiagnostics().bytes, aliases).chapters.map(chapter => chapter.path), paths);
  } finally { session.dispose(); }
  assert.deepEqual(state.paths, [aliases, aliases]);
  assert.equal(state.freed, 2);
});

test("retained link and diagnostic reports stay bound to the captured chapter order", async () => {
  for (const kind of ["links", "diagnostics"]) {
    const { api, state } = native(), session = await api.createBook(files);
    try {
      for (const names of [["foreign.md", paths[1]], [...paths].reverse(), [paths[0]]]) {
        state[kind] = kind === "links" ? links(names) : diagnostics(names);
        assert.throws(() => kind === "links" ? session.validateLinks() : session.sourceDiagnostics(),
          { code: kind === "links" ? "INVALID_LINK_REPORT" : "INVALID_BOOK_SOURCE_DIAGNOSTICS" });
      }
    } finally { session.dispose(); }
    assert.equal(state.freed, 1);
  }
});

test("canonical matching retains Unicode, literal escapes and rejection of foreign identities", () => {
  const readers = [
    [parseBookSearchIndex, search, "INVALID_BOOK_SEARCH_INDEX"],
    [parseBookLinkReport, links, "INVALID_LINK_REPORT"],
    [parseBookSourceDiagnosticsReport, diagnostics, "INVALID_BOOK_SOURCE_DIAGNOSTICS"],
  ];
  for (const [read, payload, code] of readers) {
    for (const expected of [[...aliases].reverse(), [aliases[0]], [aliases[0], aliases[0]],
      ["../guide/chapter.md", aliases[1]], ["/guide/chapter.md", aliases[1]],
      ["C:\\guide\\chapter.md", aliases[1]], ["https:chapter.md", aliases[1]],
      ["guide/\u0085chapter.md", aliases[1]], ["guide/\ud800.md", aliases[1]],
      [aliases[0], "東京/../x.md"], [aliases[0], "東京/%2E%2E.md"]]) {
      assert.throws(() => read(encode(payload()), expected), { code });
    }
    assert.throws(() => read(encode(payload(["foreign.md", paths[1]])), aliases), { code });
    assert.throws(() => read(encode(payload([...paths].reverse())), aliases), { code });
  }
  const index = parseBookSearchIndex(encode(search()), aliases);
  assert.equal(admittedBookSearchIndex(index, ["../chapter.md", paths[1]]), null);
  assert.equal(admittedBookSearchIndex(index, [...aliases].reverse()), null);
  assert.throws(() => parseBookSearchIndex(encode(search(aliases)), aliases), { code: "INVALID_BOOK_SEARCH_INDEX" });
});

test("source selections bind canonical ranges while retaining the editor's original path", () => {
  const source = "A😀éZ", original = [{ path: "./parts\\note.md", source }];
  const range = { path: "parts/note.md", start: 1, end: 7, kind: "exact" };
  const report = { chapters: [{ diagnostics: [{ source: { status: "mapped", ranges: [range] } }] }] };
  const selected = bookDiagnosticSelections(report, original).get(range);
  assert.deepEqual(selected, { path: original[0].path, source, start: 1, end: 4 });
  assert.equal(source.slice(selected.start, selected.end), "😀é");
  assert.throws(() => bookDiagnosticSelections(report, [...original, { path: "parts/note.md", source }]));
});

test("worker client and handler admit canonical reports against owned original source captures", async t => {
  const { api, state } = native(), requests = [];
  const worker = createBookWorkerClient({ workerFactory() {
    const client = new EventTarget(), scope = new EventTarget();
    let terminated = false;
    client.terminate = () => { terminated = true; };
    client.postMessage = (message, transfer = []) => {
      const data = structuredClone(message, { transfer }); requests.push(data);
      queueMicrotask(() => scope.dispatchEvent(new MessageEvent("message", { data })));
    };
    scope.postMessage = (message, transfer = []) => {
      const data = structuredClone(message, { transfer });
      if (!terminated) queueMicrotask(() => client.dispatchEvent(new MessageEvent("message", { data })));
    };
    installBookWorker(scope, api);
    return client;
  } });
  t.after(() => worker.dispose());
  const result = await worker.render(files, "search-index");
  assert.deepEqual(result.index, search());
  assert.equal(admittedBookSearchIndex(result.index, aliases), result.index);
  assert.deepEqual(requests[0].files.map(file => file.path), aliases);
  assert.deepEqual(state.paths, [aliases]);
  assert.equal(state.freed, 1);
});
