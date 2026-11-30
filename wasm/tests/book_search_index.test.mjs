// Production source-only ABI facade and index admission with explicit native
// doubles. The Rust public API tests cover actual expanded reader text.
import test from "node:test";
import assert from "node:assert/strict";
import { createBookBindings } from "../book_session.mjs";
import { parseBookSearchIndex, admittedBookSearchIndex, BOOK_SEARCH_INDEX_MAX_BYTES } from "../book_search_index.mjs";
import { createBookSearchEngine } from "../book_search_engine.mjs";

const files = [{ path: "guide/start.md", source: "# Start 😀\r\n" }, { path: "end.md", source: "# End" }];
const includes = [{ path: "shared.txt", source: "Included 日本語" }];
const encode = value => new TextEncoder().encode(JSON.stringify(value));
const bytes = text => new TextEncoder().encode(text).length;
function payload(paths = files.map(file => file.path)) {
  return { schema: "fmd-book-search-index-v1", chapters: paths.map((source, i) => ({
    source, page: "chapter" + i + ".html", title: i ? "End" : "Start 😀",
    index: { schema: "fmd-search-index-v1", entries: [
      { kind: "heading", level: 1, anchor: "same-2", text: "Heading café" },
      { kind: "paragraph", anchor: "fn-cite", text: "Included 日本語 and a citation." },
    ] },
  })) };
}
function fixture({ legacy = false } = {}) {
  const calls = { load: 0, created: 0, freed: 0, search: 0, rendered: 0, expansions: [], profiles: [] };
  let reply, failure;
  class Raw {
    constructor(paths, sources) {
      calls.created++; this.paths = paths; this.chapterCount = paths.length;
      this.sourceLength = sources.reduce((n, text) => n + bytes(text), 0);
    }
    static fromSources(paths, sources, resources, text) {
      calls.expansions.push({ resources, text }); const raw = new Raw(paths, sources);
      raw.sourceLength += text.reduce((n, source) => n + bytes(source), 0); return raw;
    }
    static fromSourcesProfiled(paths, sources, resources, text, profile) {
      calls.profiles.push(profile); return Raw.fromSources(paths, sources, resources, text);
    }
    static newWithProfile(paths, sources, profile) { calls.profiles.push(profile); return new Raw(paths, sources); }
    setAuthoringProfile(profile) { calls.profiles.push(profile); }
    setMetadata() {} setCustomCss() {} setTheme() {} setNavigation() {}
    searchIndex() {
      calls.search++; if (failure !== undefined) throw failure;
      return reply === undefined ? JSON.stringify(payload(this.paths)) : reply;
    }
    renderSite() { calls.rendered++; throw new Error("Search must not render a site"); }
    renderPdf() { calls.rendered++; throw new Error("Search must not render a PDF"); }
    renderEpub() { calls.rendered++; throw new Error("Search must not render an EPUB"); }
    free() { calls.freed++; }
  }
  if (legacy) delete Raw.prototype.searchIndex;
  return { calls, bindings: createBookBindings(async () => { calls.load++; return Raw; }),
    reply: value => { reply = value; }, fail: value => { failure = value; } };
}
const invalid = action => assert.throws(action, { code: "INVALID_BOOK_SEARCH_INDEX" });

test("one-shot rendered book index preserves chapter order, include sources and applied profile without resource reads", async () => {
  const f = fixture(), options = { profile: "commonmark-gfm", includeSources: includes };
  for (const field of ["images", "fontAssets", "customCss", "appearance", "title", "font", "fontScale", "running"])
    Object.defineProperty(options, field, { get() { throw new Error("Do not read " + field); } });
  const result = await f.bindings.buildBookSearchIndex(files, options);
  assert.equal(result.format, "book-search-index"); assert.equal(result.mimeType, "application/json");
  assert.equal(result.filename("reader"), "reader.json");
  assert.equal(result.profile, "commonmark-gfm");
  assert.equal(result.sourceLength, [...files, ...includes].reduce((n, f) => n + bytes(f.source), 0));
  assert.deepEqual(parseBookSearchIndex(result.bytes, files.map(f => f.path)), payload());
  assert.deepEqual(f.calls.expansions, [{ resources: ["shared.txt"], text: ["Included 日本語"] }]);
  assert.deepEqual(f.calls.profiles, ["commonmark-gfm", "commonmark-gfm"]);
  assert.equal(f.calls.freed, 1); assert.equal(f.calls.rendered, 0);
  assert.deepEqual(new Uint8Array(await result.blob().arrayBuffer()), result.bytes);
});
test("retained session index reads are repeatable and disposed/native-failure paths do not leak handles", async () => {
  const f = fixture(), session = await f.bindings.createBook(files);
  assert.deepEqual(session.searchIndex().bytes, session.searchIndex().bytes);
  session.dispose(); session.dispose(); assert.equal(f.calls.freed, 1);
  assert.throws(() => session.searchIndex(), /disposed/);
  f.fail("native search failure " + "x".repeat(4096));
  await assert.rejects(f.bindings.buildBookSearchIndex(files), error => error.message.length === 2048);
  assert.equal(f.calls.freed, 2); assert.equal(f.calls.rendered, 0);
});
test("old native packages fail explicitly without rendering or exporting fallback content", async () => {
  const f = fixture({ legacy: true });
  await assert.rejects(f.bindings.buildBookSearchIndex(files), { code: "UNSUPPORTED_BOOK_SEARCH_INDEX" });
  assert.equal(f.calls.created, 1); assert.equal(f.calls.freed, 1); assert.equal(f.calls.rendered, 0);
});
test("malformed or foreign native search indexes cannot escape the one-shot facade", async () => {
  const f = fixture();
  for (const value of ["{", JSON.stringify(payload(["foreign.md", "end.md"])),
    JSON.stringify({ ...payload(), chapters: payload().chapters.slice(0, 1) })]) {
    f.reply(value);
    await assert.rejects(f.bindings.buildBookSearchIndex(files), { code: "INVALID_BOOK_SEARCH_INDEX" });
  }
  assert.equal(f.calls.freed, 3); assert.equal(f.calls.rendered, 0);
});
test("public index admission owns nested data and accepts exact byte views and encoded heading identities", () => {
  const value = payload(); value.chapters[0].index.entries[0].anchor = "café-東京-%literal";
  const encoded = encode(value), padded = new Uint8Array(encoded.length + 8); padded.set(encoded, 4);
  const index = parseBookSearchIndex(padded.subarray(4, -4), files.map(f => f.path)); padded.fill(0);
  assert.deepEqual(index, value); assert.equal(Object.isFrozen(index.chapters[0].index.entries[0]), true);
  assert.throws(() => { index.chapters[0].index.entries[0].anchor = "changed"; }, TypeError);
  assert.equal(admittedBookSearchIndex(index, files.map(f => f.path)), index);
  assert.equal(admittedBookSearchIndex(value, files.map(f => f.path)), null);
  assert.equal(admittedBookSearchIndex(index, ["end.md", "guide/start.md"]), null);
});
test("index admission rejects invalid bytes, schema, UTF-8 and incomplete source identity", () => {
  const bom = new Uint8Array(encode(payload()).length + 3); bom.set([0xef, 0xbb, 0xbf]); bom.set(encode(payload()), 3);
  for (const value of [null, "{}", [], new Uint8Array(), new Uint8Array([0xc0, 0xaf]), bom,
    new Uint8Array([123]), new Uint8Array(BOOK_SEARCH_INDEX_MAX_BYTES + 1)])
    invalid(() => parseBookSearchIndex(value));
  if (typeof SharedArrayBuffer === "function")
    invalid(() => parseBookSearchIndex(new Uint8Array(new SharedArrayBuffer(8))));
  for (const value of [{}, { ...payload(), schema: "wrong" }, { ...payload(), chapters: [] }])
    invalid(() => parseBookSearchIndex(encode(value)));
  invalid(() => parseBookSearchIndex(encode(payload()), ["end.md", "guide/start.md"]));
  invalid(() => parseBookSearchIndex(encode(payload()), ["guide/start.md"]));
});
test("unsafe/ambiguous destinations, malformed Unicode and invalid entry data fail before selection", () => {
  for (const page of ["index.html", "~fmd-search.html", "../other.html", ".hidden.html", "http:x.html",
    "a/b.html", "a\\b.html", "x.html#target", "x%20.html", "x.html?query", "x".repeat(256) + ".html"]) {
    const value = payload(); value.chapters[0].page = page;
    invalid(() => parseBookSearchIndex(encode(value)));
  }
  for (const change of [
    v => { v.chapters[1].page = "CHAPTER0.html"; },
    v => { v.chapters[1].source = v.chapters[0].source; },
    v => { v.chapters[0].source = "../escape.md"; },
    v => { v.chapters[0].title = "\ud800"; },
    v => { v.chapters[0].index.entries[0].text = "\udc00"; },
    v => { v.chapters[0].index.entries[0].kind = "html"; },
    v => { v.chapters[0].index.entries[0].anchor = "bad\nid"; },
    v => { v.chapters[0].index.entries[0].anchor = "x".repeat(4097); },
    v => { v.chapters[0].index.entries[0].level = 7; },
    v => { v.chapters[0].index.entries[1].level = 1; },
  ]) { const value = payload(); change(value); invalid(() => parseBookSearchIndex(encode(value))); }
});
test("cooperative row preparation matches offline preparation and cancels without publishing partial rows", async () => {
  const engine = createBookSearchEngine(), value = payload(["large.md"]);
  value.chapters[0].index.entries = Array.from({ length: 2500 }, (_, i) => ({
    kind: "paragraph", anchor: "part-" + i, text: "needle " + i,
  }));
  let slices = 0;
  const rows = await engine.prepareAsync(value, { yieldTask: async () => { slices++; } });
  assert.deepEqual(rows, engine.prepare(value)); assert.equal(slices, 2);
  let cancelled = false;
  assert.equal(await engine.prepareAsync(value, { cancelled: () => cancelled,
    yieldTask: async () => { cancelled = true; } }), null);
  const match = await engine.search(rows, "needle");
  assert.equal(match.total, 2500); assert.equal(match.results.length, 200);
});
