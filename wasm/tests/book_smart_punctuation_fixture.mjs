// Production book adapters and worker transport around an explicit native ABI
// double. Payloads observe source-policy selection; they do not parse Markdown,
// render real PDF/EPUB, or prove punctuation semantics (covered by Rust tests).
import { isMainThread, parentPort, workerData } from "node:worker_threads";
import { nativeBookFixture } from "./book_pdfa_fixture.mjs";
import { createRetainedBook, createCachedBookRenderer } from "../book_retained.mjs";
import { installBookWorker } from "../book_worker.mjs";
import { renderBookSelectedPreview, renderBookSessionChapterPreview } from "../book_site_preview.mjs";

const encode = value => new TextEncoder().encode(JSON.stringify(value));

export function punctuationFixture({ old = false, mismatch = false, load } = {}) {
  const f = nativeBookFixture({ load }), { NativeBook, state, api } = f;
  state.policies = [];
  state.rejectPolicy = false;
  state.ignorePolicy = false;
  const select = (book, profile, smartPunctuation, expanded) => {
    book.settings.profile = profile;
    book.settings.smartPunctuation = mismatch ? false : smartPunctuation;
    state.policies.push({ profile, smartPunctuation, expanded });
    return book;
  };
  NativeBook.newWithProfile = (paths, sources, profile) =>
    select(new NativeBook(paths, sources), profile, false, false);
  NativeBook.fromSourcesProfiled = (paths, sources, includePaths, includes, profile) =>
    select(NativeBook.fromSources(paths, sources, includePaths, includes), profile, false, true);
  NativeBook.prototype.setAuthoringProfile = function(profile) { this.settings.profile = profile; };
  if (!old) {
    NativeBook.newWithSourceOptions = (paths, sources, profile, smartPunctuation) =>
      select(new NativeBook(paths, sources), profile, smartPunctuation, false);
    NativeBook.fromSourcesWithOptions = (paths, sources, includePaths, includes, profile, smartPunctuation) =>
      select(NativeBook.fromSources(paths, sources, includePaths, includes), profile, smartPunctuation, true);
    Object.defineProperty(NativeBook.prototype, "smartPunctuation", {
      get() { return this.settings.smartPunctuation ?? false; }, configurable: true,
    });
    NativeBook.prototype.setSmartPunctuation = function(enabled) {
      if (state.rejectPolicy) throw Object.assign(Error("Native rebuild rejected"), { code: "FIXTURE_REBUILD" });
      if (!state.ignorePolicy) this.settings.smartPunctuation = enabled;
    };
  }
  NativeBook.prototype.renderChapterPreview = function(selected) {
    return encode({ schema: "fmd-book-chapter-preview-v1", selected,
      pages: this.files.map((file, i) => ({ path: `chapter-${i}.html`, source: file.path, title: `Fixture ${i}` })),
      html: JSON.stringify({ settings: this.settings, source: this.files[selected].source }) });
  };
  NativeBook.prototype.searchIndex = function() {
    return JSON.stringify({ schema: "fmd-book-search-index-v1",
      chapters: this.files.map((file, i) => ({ source: file.path, page: `chapter-${i}.html`, title: `Fixture ${i}`,
        index: { schema: "fmd-search-index-v1", entries: [{ kind: "paragraph", anchor: "",
          text: JSON.stringify({ source: file.source, smartPunctuation: this.smartPunctuation }) }] } })) });
  };
  NativeBook.prototype.sourceDiagnostics = function() {
    return JSON.stringify({ schema: "fmd-book-source-diagnostics-v1", coordinateSpace: "expanded_chapter",
      chapters: this.files.map(file => ({ path: file.path,
        sourceBytes: new TextEncoder().encode(file.source).length, diagnostics: [] })),
      summary: { chapters: this.chapterCount, diagnostics: 0 } });
  };
  NativeBook.prototype.verifyPdf = function() {
    return JSON.stringify({ schema: "fmd-book-pdf-verification-v1", scope: "assembled-pdf-publication",
      layout: { schema_version: "1", target: "pdf", verdict: "clean", page_count: 1,
        digest: "fnv1a64:0123456789abcdef", anchors: { resolved: 0, unresolved: [] }, findings: [],
        pages: [{ number: 1, runs: [{ text: JSON.stringify({ settings: this.settings, files: this.files, includes: this.includes }),
          x: 36, y: 720, size: 12, kind: "body" }] }] },
      navigation: { schema: "fmd-book-link-report-v1", scope: "expanded-html-navigation",
        chapters: this.files.map(file => ({ path: file.path, checked: 0, external: 0, unchecked: 0, findings: [] })),
        summary: { chapters: this.chapterCount, checked: 0, external: 0, unchecked: 0, findings: 0 } },
      destinations: [], pagination: { requestedOptimal: false, strategy: "greedy", fallback: null,
        paragraphVariants: { status: "not_requested", attemptedParagraphs: 0, limitedParagraphs: 0,
          offeredParagraphs: 0, selectedAlternatives: 0, paragraphItemLimit: false, retainedLineLimit: false,
          measurementWorkLimit: false, candidateStateLimit: false, failure: null } } });
  };
  const preview = engine => engine.renderBookSite();
  const retained = createRetainedBook(api, preview, renderBookSessionChapterPreview);
  const cache = createCachedBookRenderer(retained, preview);
  const engine = { ...api, renderRetainedBook: cache.render, clearRetainedBook: cache.clear,
    renderBookSelectedPreview: (files, options, selected) => renderBookSelectedPreview(api, files, options, selected) };
  return { ...f, engine, retained, cache };
}

if (!isMainThread) {
  const f = punctuationFixture(workerData);
  installBookWorker({
    addEventListener(kind, listener) { if (kind === "message") parentPort.on(kind, data => listener({ data })); },
    postMessage(value, transfer) { parentPort.postMessage(value, transfer); },
  }, f.engine);
}
