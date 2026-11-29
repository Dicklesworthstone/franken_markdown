// Production facade with explicit generated-binding doubles. These tests cover
// native dispatch and request ownership; Rust tests cover index semantics.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { SourceTextModule, SyntheticModule } from "node:vm";
import {
  normalizeSearchOptions, searchIndexReceipt, validateSearchIndex,
  SEARCH_INDEX_SOURCE_LIMIT, SEARCH_INDEX_REPORT_LIMIT,
} from "./render_typography.mjs";

const source = "\ufeff# Guide\r\n\r\n```rust\r\nlet needle = 1;\r\n```\r\n";
function gate() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}
function index(fullContent, profile, text = "native code needle") {
  return { schema: "fmd-search-index-v1", entries: [
    { kind: "heading", level: 1, anchor: "guide", text: "Guide" },
    { kind: "paragraph", anchor: "guide", text },
  ], ...(fullContent ? { fullContent: true } : {}),
  ...(profile === undefined ? {} : { profile }) };
}
async function fixture({ full = true, short = false, hold, report, raw, failure } = {}) {
  const calls = [];
  let inits = 0;
  const bindings = {
    default() { inits++; return hold?.promise ?? Promise.resolve(); },
    renderHtmlConfiguredAdvanced() {}, renderPdfConfiguredMulti() {},
    renderSvgConfigured() {}, renderEpubConfigured() {}, capabilities() {},
    accessibilityAudit() {}, documentStats() {}, semanticDiff() {}, renderSemanticDiffHtml() {},
  };
  const bind = (name, length) => {
    const fn = (...args) => {
      calls.push({ name, args });
      if (failure) throw failure;
      return raw ?? JSON.stringify(report === undefined
        ? index(name === "searchIndexFull", args[1], args[0]) : report);
    };
    Object.defineProperty(fn, "length", { value: length });
    bindings[name] = fn;
  };
  bind("searchIndex", 1);
  bind("searchIndexProfiled", 2);
  if (full) bind("searchIndexFull", short ? 1 : 2);
  const native = new SyntheticModule(Object.keys(bindings), function() {
    for (const [name, value] of Object.entries(bindings)) this.setExport(name, value);
  });
  const helpers = new Map();
  for (const file of ["pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    helpers.set("./" + file, new SourceTextModule(await readFile(new URL(file, import.meta.url), "utf8")));
  const module = new SourceTextModule(await readFile(new URL("franken_markdown.js", import.meta.url), "utf8"));
  await module.link(name => name === "./pkg/franken_markdown.js" ? native : helpers.get(name));
  await module.evaluate();
  return { api: module.namespace, calls, get inits() { return inits; } };
}

test("search captures canonical coverage and dialect without invoking accessors", () => {
  const options = { fullContent: true, profile: "commonmark-gfm" };
  const owned = normalizeSearchOptions(options);
  options.fullContent = false; options.profile = "gfm-plus";
  assert.deepEqual(owned, { fullContent: true, profile: "commonmark-gfm" });
  assert.equal(Object.isFrozen(owned), true);
  for (const value of [undefined, {}, { fullContent: false }, { fullContent: undefined }, Object.create(null)])
    assert.deepEqual(normalizeSearchOptions(value), {});
  for (const value of [null, [], "full", { fullContent: 1 }, { fullContent: "true" },
    { profile: null }, { profile: "gfm" }, { allowRawHtml: true }, { pdfImages: [] },
    Object.create({ fullContent: true }), { [Symbol("fullContent")]: true },
    { get fullContent() { assert.fail("coverage accessor"); } },
    { get profile() { assert.fail("profile accessor"); } }])
    assert.throws(() => normalizeSearchOptions(value), { code: "INVALID_OPTIONS" });
});

test("omitted and false coverage preserve the legacy binding and report", async () => {
  const f = await fixture({ full: false });
  for (const options of [undefined, {}, { fullContent: false }]) {
    assert.deepEqual(await f.api.searchIndex(source, options), index(false, undefined, source));
    assert.deepEqual(f.calls.at(-1), { name: "searchIndex", args: [source] });
  }
  assert.deepEqual(await f.api.searchIndex(source, { fullContent: false, profile: "gfm-plus" }),
    index(false, "gfm-plus", source));
  assert.deepEqual(f.calls.at(-1), { name: "searchIndexProfiled", args: [source, "gfm-plus"] });
  assert.equal(f.inits, 1);
});

test("full search dispatches only to the native full index and keeps all entries", async () => {
  const f = await fixture();
  for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
    const actual = await f.api.searchIndex(source, { fullContent: true, profile });
    assert.deepEqual(actual, index(true, profile, source));
    assert.deepEqual(f.calls.at(-1), { name: "searchIndexFull", args: [source, profile] });
  }
  const renderer = await f.api.createRenderer();
  assert.deepEqual(await renderer.searchIndex(source, { fullContent: true }), index(true, undefined, source));
  assert.equal(f.inits, 1);
});

for (const warm of [false, true]) test("full search owns options and coerced source before " + (warm ? "warm" : "cold") + " init", async () => {
  const hold = warm ? undefined : gate(), f = await fixture({ hold });
  if (warm) await f.api.init();
  let markdown = source, reads = 0;
  const options = { fullContent: true, profile: "commonmark-gfm" };
  const pending = f.api.searchIndex({ toString() { reads++; return markdown; } }, options);
  markdown = "changed"; options.fullContent = false; options.profile = "gfm-plus";
  assert.equal(f.calls.length, 0);
  hold?.resolve();
  assert.deepEqual(await pending, index(true, "commonmark-gfm", source));
  assert.equal(reads, 1);
  assert.deepEqual(f.calls, [{ name: "searchIndexFull", args: [source, "commonmark-gfm"] }]);
});

test("missing or short native full binding is refused before source coercion and startup", async () => {
  for (const settings of [{ full: false }, { short: true }]) {
    const f = await fixture(settings);
    await assert.rejects(f.api.searchIndex({ toString() { assert.fail("source coercion"); } },
      { fullContent: true }), { code: "UNSUPPORTED_WASM_PACKAGE" });
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  }
});

test("full search admits UTF-8 source and options before native startup", async () => {
  const f = await fixture();
  for (const text of ["x".repeat(SEARCH_INDEX_SOURCE_LIMIT + 1),
    "中".repeat(Math.floor(SEARCH_INDEX_SOURCE_LIMIT / 3) + 1)])
    await assert.rejects(f.api.searchIndex(text, { fullContent: true }), { code: "BUDGET_EXCEEDED" });
  await assert.rejects(f.api.searchIndex("\ud800", { fullContent: true }), TypeError);
  for (const options of [{ fullContent: null }, { fullContent: true, fontAssets: [] }])
    await assert.rejects(f.api.searchIndex({ toString() { assert.fail("source coercion"); } }, options),
      { code: "INVALID_OPTIONS" });
  assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
});

test("native full index must acknowledge coverage and the requested dialect", async () => {
  for (const report of [index(false, "gfm-plus"), index(true, undefined),
    index(true, "commonmark-gfm"), { ...index(true, "gfm-plus"), fullContent: false }]) {
    const f = await fixture({ report });
    await assert.rejects(f.api.searchIndex(source, { fullContent: true, profile: "gfm-plus" }),
      { code: "INVALID_WASM_RESPONSE" });
  }
  const inherited = Object.assign(Object.create({ fullContent: true }), index(false, undefined));
  assert.throws(() => searchIndexReceipt(inherited, { fullContent: true }),
    { code: "UNSUPPORTED_WASM_PACKAGE" });
  const getter = { ...index(false, undefined), get fullContent() { assert.fail("receipt accessor"); } };
  assert.throws(() => searchIndexReceipt(getter, { fullContent: true }),
    { code: "UNSUPPORTED_WASM_PACKAGE" });
});

test("malformed or oversized full reports fail before results escape the facade", async () => {
  for (const report of [null, [], {}, { ...index(true), schema: "other" },
    { ...index(true), entries: [{ kind: "heading", level: 7, anchor: "x", text: "x" }] },
    { ...index(true), entries: [{ kind: "paragraph", level: 1, anchor: "x", text: "x" }] },
    { ...index(true), entries: [{ kind: "paragraph", anchor: 1, text: "x" }] }]) {
    const f = await fixture({ report });
    await assert.rejects(f.api.searchIndex(source, { fullContent: true }), { code: "INVALID_WASM_RESPONSE" });
  }
  const sparse = { ...index(true), entries: new Array(1) };
  assert.throws(() => validateSearchIndex(sparse, { fullContent: true }), { code: "INVALID_WASM_RESPONSE" });
  const oversized = await fixture({ raw: " ".repeat(SEARCH_INDEX_REPORT_LIMIT + 1) });
  await assert.rejects(oversized.api.searchIndex(source, { fullContent: true }), { code: "BUDGET_EXCEEDED" });
});

test("native failures remain actionable without silently falling back to legacy search", async () => {
  const failure = new Error("native index refused input"), f = await fixture({ failure });
  await assert.rejects(f.api.searchIndex(source, { fullContent: true }), error => error === failure);
  assert.deepEqual(f.calls, [{ name: "searchIndexFull", args: [source, undefined] }]);
});

