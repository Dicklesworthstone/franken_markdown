// Actual worker client/handler and transferable envelopes with an explicit native
// index producer. Generated WASM and native rendering have separate tests.
import test from "node:test";
import assert from "node:assert/strict";
import { createBookWorkerClient, installBookWorker } from "../book_worker.mjs";
import { admittedBookSearchIndex } from "../book_search_index.mjs";

const files = [{ path: "start.md", source: "# Start 😀" }, { path: "end.md", source: "# End" }];
const includes = [{ path: "shared.txt", source: "共有 source" }];
const byteLength = text => new TextEncoder().encode(text).length;
const sourceLength = (f = files, resources = []) => [...f, ...resources].reduce((n, f) => n + byteLength(f.source), 0);
const value = (f = files) => ({ schema: "fmd-book-search-index-v1", chapters: f.map((file, i) => ({
  source: file.path, page: "chapter" + i + ".html", title: "Chapter " + i,
  index: { schema: "fmd-search-index-v1", entries: [{ kind: "paragraph", anchor: "section", text: "Visible 日本語" }] },
})) });
const bytes = v => new TextEncoder().encode(JSON.stringify(v));
const result = (f = files, options = {}) => ({ bytes: bytes(value(f)),
  sourceLength: sourceLength(f, options.includeSources ?? []),
  ...(options.profile === undefined ? {} : { profile: options.profile }) });
function transport(engine, mutate) {
  const workers = [], requests = [];
  return { workers, requests, factory() {
    const worker = new EventTarget(), scope = new EventTarget();
    worker.terminated = false; worker.terminate = () => { worker.terminated = true; };
    worker.reply = data => worker.dispatchEvent(new MessageEvent("message", { data }));
    worker.postMessage = (data, transfer = []) => {
      const copy = structuredClone(data, { transfer }); requests.push(copy); mutate?.(copy);
      if (engine) queueMicrotask(() => scope.dispatchEvent(new MessageEvent("message", { data: copy })));
    };
    scope.postMessage = (data, transfer = []) => {
      const copy = structuredClone(data, { transfer });
      if (!worker.terminated) queueMicrotask(() => worker.reply(copy));
    };
    if (engine) installBookWorker(scope, engine);
    workers.push(worker); return worker;
  } };
}
test("worker builds a source-only complete index and returns a privately admitted immutable capture", async t => {
  const calls = [], native = { buildBookSearchIndex(f, options) { calls.push({ f, options }); return result(f, options); } };
  const wire = transport(native), worker = createBookWorkerClient({ workerFactory: wire.factory, retainBook: true });
  t.after(() => worker.dispose());
  const options = { profile: "commonmark-gfm", includeSources: includes };
  for (const key of ["images", "fontAssets", "customCss", "appearance", "running", "title"])
    Object.defineProperty(options, key, { get() { throw new Error("Unexpected resource/presentation read: " + key); } });
  const output = await worker.render(files, "search-index", options);
  assert.equal(output.format, "book-search-index"); assert.equal(output.extension, "json");
  assert.equal(output.profile, "commonmark-gfm"); assert.equal(output.sourceLength, sourceLength(files, includes));
  assert.deepEqual(output.index, value()); assert.equal(Object.isFrozen(output.index.chapters[0].index.entries[0]), true);
  assert.equal(admittedBookSearchIndex(output.index, ["start.md", "end.md"]), output.index);
  output.bytes.fill(0); assert.equal(output.index.chapters[0].index.entries[0].text, "Visible 日本語");
  assert.equal(calls.length, 1); assert.deepEqual(calls[0].options.images, []); assert.deepEqual(calls[0].options.fontAssets, []);
  assert.equal(wire.requests[0].retainBook, undefined); assert.equal(worker.hasRetainedBook, false);
  assert.equal(wire.workers[0].terminated, true); assert.equal(worker.busy, false);
});
test("both native handler and receiving client reject foreign paths, source byte counts and profile receipts", async t => {
  for (const endpoint of ["native", "client"]) for (const fault of ["path", "order", "bytes", "profile"]) {
    const corrupt = output => {
      if (fault === "bytes") output.sourceLength++;
      else if (fault === "profile") output.profile = "gfm-plus";
      else {
        const index = value(); if (fault === "path") index.chapters[0].source = "other.md";
        else index.chapters.reverse();
        output.bytes = bytes(index);
      }
      return output;
    };
    const wire = transport(endpoint === "native" ? {
      buildBookSearchIndex(f, options) { return corrupt(result(f, options)); },
    } : undefined);
    const worker = createBookWorkerClient({ workerFactory: wire.factory }); t.after(() => worker.dispose());
    const work = worker.render(files, "search-index", { profile: "commonmark-gfm", includeSources: includes });
    if (endpoint === "client") wire.workers[0].reply(corrupt({
      schemaVersion: 1, id: 1, format: "search-index", bookAuthoringProfile: "commonmark-gfm",
      ...result(files, { profile: "commonmark-gfm", includeSources: includes }),
    }));
    await assert.rejects(work, error => ["WORKER_PROTOCOL_ERROR", "INVALID_BOOK_SEARCH_INDEX", "UNSUPPORTED_BOOK_PROFILE"].includes(error.code));
    assert.equal(worker.busy, false); assert.equal(wire.workers[0].terminated, true);
  }
});
test("a custom transport cannot redefine the source capture used to validate its own reply", async t => {
  const wire = transport({ buildBookSearchIndex: result }, request => {
    request.files[0].path = "foreign.md";
    request.files[0].source = "same-size";
  });
  const worker = createBookWorkerClient({ workerFactory: wire.factory }); t.after(() => worker.dispose());
  await assert.rejects(worker.render(files, "search-index"), error =>
    ["WORKER_PROTOCOL_ERROR", "INVALID_BOOK_SEARCH_INDEX"].includes(error.code));
  assert.equal(files[0].path, "start.md"); assert.equal(files[0].source, "# Start 😀");
});
test("handler capture precedes native callbacks that might mutate their source arguments", async t => {
  const wire = transport({ buildBookSearchIndex(f, options) {
    f[0].path = "foreign.md"; return result(f, options);
  } });
  const worker = createBookWorkerClient({ workerFactory: wire.factory }); t.after(() => worker.dispose());
  await assert.rejects(worker.render(files, "search-index"), { code: "INVALID_BOOK_SEARCH_INDEX" });
});
test("cancel physically retires the index worker and late replies cannot replace a newer query capture", async t => {
  const wire = transport(), worker = createBookWorkerClient({ workerFactory: wire.factory }); t.after(() => worker.dispose());
  const old = worker.render(files, "search-index"), rejected = assert.rejects(old, { code: "EXPORT_CANCELLED" });
  worker.cancel(); await rejected;
  const next = worker.render(files, "search-index");
  wire.workers[0].reply({ schemaVersion: 1, id: 1, format: "search-index", ...result() });
  assert.equal(worker.busy, true);
  wire.workers[1].reply({ schemaVersion: 1, id: 2, format: "search-index", ...result() });
  assert.deepEqual((await next).index, value()); assert.equal(wire.workers[0].terminated, true);
});
test("missing native index capability and smaller output budgets fail without invoking site rendering", async t => {
  let site = 0;
  const wire = transport({ renderBookSite() { site++; throw new Error("Unwanted fallback"); } });
  const worker = createBookWorkerClient({ workerFactory: wire.factory }); t.after(() => worker.dispose());
  await assert.rejects(worker.render(files, "search-index"), { code: "UNSUPPORTED_BOOK_SEARCH_INDEX" });
  assert.equal(site, 0);
  const bounded = transport({ buildBookSearchIndex: result });
  const small = createBookWorkerClient({ workerFactory: bounded.factory, maxOutputBytes: 16 }); t.after(() => small.dispose());
  await assert.rejects(small.render(files, "search-index"), { code: "OUTPUT_LIMIT" });
});
test("source-only search does not acquire retained source-update or chapter-selection authority", async t => {
  const wire = transport(), worker = createBookWorkerClient({ workerFactory: wire.factory, retainBook: true }); t.after(() => worker.dispose());
  await assert.rejects(worker.render(files, "search-index", {}, { selectedChapter: 0 }), { code: "INVALID_OPTIONS" });
  await assert.rejects(worker.renderSources(files, "search-index", { expectedRevision: 1, includeSources: [] }));
  assert.equal(wire.workers.length, 0);
});
