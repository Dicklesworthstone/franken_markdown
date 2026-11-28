// Exercise the actual public facade with generated-binding doubles. These tests
// prove admission before UTF-8 encoding, allocation and asynchronous init; they
// do not claim generated-WASM rendering or browser execution.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { SourceTextModule, SyntheticModule } from "node:vm";

const utf8 = value => new TextEncoder().encode(value);
const source = "\ufeff# Café e\u0301 \ud83d\ude42\r\n\r\nlast\r\n";
const diagnostics = [{ severity: "warning", start: 3, end: 7,
  code: "parser_limit", message: "Native parser finding", scope: undefined }];
const malformed = ["\ud800", "\udfff", "head\ud800tail", "head\udc00tail",
  "\ud800\ud800", "\udc00\ud800", "\ud83d\ude42\ud800"];

function gate() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}
async function fixture({ hold } = {}) {
  const calls = [], metadata = [];
  let inits = 0, frees = 0;
  const render = (name, format, length) => {
    const binding = (...args) => {
      calls.push({ name, args });
      const input = format === "diff-html" ? args[0] + args[1] : args[0];
      return { format, extension: format === "diff-html" ? "html" : format,
        mimeType: format === "pdf" ? "application/pdf" : "text/html; charset=utf-8",
        sourceLength: utf8(input).length, bytes: utf8("binding-double:" + name),
        diagnosticsJson: () => JSON.stringify(diagnostics), free() { frees++; } };
    };
    Object.defineProperty(binding, "length", { value: length });
    return binding;
  };
  const bindings = {
    default() { inits++; return hold?.promise ?? Promise.resolve(); },
    renderSvgConfigured() {}, renderEpubConfigured() {}, capabilities() {},
    sourceMetadata(value) { metadata.push(value); return "{}"; },
  };
  for (const [name, format, count] of [
    ["renderHtmlConfiguredAdvanced", "html", 21],
    ["renderHtmlConfiguredProfiled", "html", 22],
    ["renderHtmlConfiguredMetadata", "html", 23],
    ["renderPdfConfiguredMulti", "pdf", 28],
    ["renderPdfConfiguredPage", "pdf", 29],
    ["renderPdfConfiguredRunning", "pdf", 33],
    ["renderPdfConfiguredRunningImages", "pdf", 36],
    ["renderPdfConfiguredGrid", "pdf", 37],
    ["renderPdfConfiguredArchival", "pdf", 39],
    ["renderPdfConfiguredProfiled", "pdf", 40],
    ["renderSemanticDiffHtml", "diff-html", 4],
    ["renderSemanticDiffHtmlProfiled", "diff-html", 5],
  ]) bindings[name] = render(name, format, count);
  for (const method of ["documentStats", "searchIndex", "accessibilityAudit", "semanticDiff"]) {
    for (const profiled of [false, true]) {
      const name = method + (profiled ? "Profiled" : "");
      const binding = (...args) => {
        calls.push({ name, args });
        return JSON.stringify({ source: args[0], ...(method === "semanticDiff" ? { after: args[1] } : {}),
          nativeField: { retained: true } });
      };
      Object.defineProperty(binding, "length", { value: method === "semanticDiff" ? 5 : 2 });
      bindings[name] = binding;
    }
  }
  const native = new SyntheticModule(Object.keys(bindings), function() {
    for (const [name, value] of Object.entries(bindings)) this.setExport(name, value);
  });
  const helpers = new Map();
  for (const file of ["pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    helpers.set("./" + file, new SourceTextModule(await readFile(new URL(file, import.meta.url), "utf8")));
  const module = new SourceTextModule(await readFile(new URL("franken_markdown.js", import.meta.url), "utf8"));
  await module.link(name => name === "./pkg/franken_markdown.js" ? native : helpers.get(name));
  await module.evaluate();
  return { api: module.namespace, calls, metadata, get inits() { return inits; }, get frees() { return frees; } };
}

const documents = ["renderHtml", "renderPdf", "documentStats", "searchIndex", "accessibilityAudit"];
for (const method of documents) {
  test(method + " refuses malformed source before initialization or native analysis", async () => {
    for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
      const f = await fixture();
      for (const input of malformed)
        await assert.rejects(f.api[method](input, { profile }), /unpaired surrogate/);
      assert.equal(f.inits, 0);
      assert.equal(f.calls.length, 0);
      assert.equal(f.metadata.length, 0);
    }
  });
  for (const warm of [false, true]) {
    test(method + " preserves source spelling and one coercion across " + (warm ? "warm" : "cold") + " init", async () => {
      const hold = warm ? undefined : gate(), f = await fixture({ hold });
      if (warm) await f.api.init();
      let value = source, reads = 0;
      const pending = f.api[method]({ toString() { reads++; return value; } }, { profile: "gfm-plus" });
      value = "# Later source";
      hold?.resolve();
      const output = await pending;
      assert.equal(reads, 1);
      assert.equal(f.calls.length, 1);
      assert.equal(f.calls[0].args[0], source);
      assert.equal(output.profile, "gfm-plus");
      if (method.startsWith("render")) {
        assert.equal(output.sourceLength, utf8(source).length);
        assert.deepEqual(output.diagnostics, JSON.parse(JSON.stringify(diagnostics)));
        assert.equal(f.frees, 1);
      } else assert.deepEqual(output.nativeField, { retained: true });
    });
  }
}

for (const method of ["semanticDiff", "renderSemanticDiff"]) {
  test(method + " refuses either malformed revision without initialization or native calls", async () => {
    for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
      const f = await fixture();
      for (const input of malformed) {
        await assert.rejects(f.api[method](input, source, { profile }), /unpaired surrogate/);
        await assert.rejects(f.api[method](source, input, { profile }), /unpaired surrogate/);
      }
      assert.equal(f.inits, 0);
      assert.equal(f.calls.length, 0);
      assert.equal(f.metadata.length, 0);
    }
  });
  test(method + " captures both valid revisions verbatim once", async () => {
    const hold = gate(), f = await fixture({ hold });
    let old = source, next = source + "second", oldReads = 0, nextReads = 0;
    const pending = f.api[method]({ toString() { oldReads++; return old; } },
      { toString() { nextReads++; return next; } }, { oldName: " Before ", newName: " After " });
    old = "changed"; next = "changed";
    hold.resolve(); await pending;
    assert.equal(oldReads, 1); assert.equal(nextReads, 1);
    assert.deepEqual(f.calls[0].args, [source, source + "second", " Before ", " After "]);
  });
}

test("valid source coercions and surrogate pairs retain the legacy ABI", async () => {
  const values = ["", null, undefined, 0, false, 23n, "\u0000", "\ud800\udc00", "\udbff\udfff",
    "\ud83d\ude42".repeat(64), "\ufffd", source];
  const f = await fixture();
  for (const method of documents) for (const value of values) {
    await f.api[method](value);
    assert.equal(f.calls.at(-1).args[0], String(value));
  }
  await f.api.renderHtml(source);
  assert.equal(f.calls.at(-1).args.length, 19);
  await f.api.renderPdf(source);
  assert.equal(f.calls.at(-1).args.length, 27);
});

for (const method of ["renderHtml", "renderPdf"]) {
  test(method + " refuses invalid or oversized source before reading asset options", async () => {
    const f = await fixture();
    const options = { get pdfImages() { assert.fail("source must be admitted before resource access"); },
      get fontAssets() { assert.fail("source must be admitted before resource access"); } };
    await assert.rejects(f.api[method]("\ud800", options), /unpaired surrogate/);
    await assert.rejects(f.api[method]("x".repeat(32 * 1024 * 1024 + 1), options), /byte limit/);
    await assert.rejects(f.api[method]("\u20ac".repeat(Math.floor(32 * 1024 * 1024 / 3) + 1), options), /byte limit/);
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0); assert.equal(f.metadata.length, 0);
  });
  test(method + " admits resource counts before inspecting array entries", async () => {
    const f = await fixture();
    for (const [field, count] of [["pdfImages", 4097], ["fontAssets", 6]]) {
      const values = new Array(count);
      Object.defineProperty(values, "0", { get() { assert.fail("count must precede entry access"); } });
      await assert.rejects(f.api[method](source, { [field]: values }), /at most/);
    }
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  });
  test(method + " refuses ambiguous, empty and oversized image destinations before init", async () => {
    const f = await fixture(), one = new Uint8Array([1]);
    for (const options of [
      { pdfImages: [{ destination: "empty", bytes: new Uint8Array() }] },
      { pdfImages: [{ destination: "same", bytes: one }, { destination: " same ", bytes: one }] },
      { pdfImages: [{ destination: "\ud800", bytes: one }] },
      { pdfImages: [{ destination: "\u00e9".repeat(32769), bytes: one }] },
      { pdfImages: [{ destination: "a".repeat(32769), bytes: one },
        { destination: "b".repeat(32769), bytes: one }] },
    ]) await assert.rejects(f.api[method](source, options));
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  });
  test(method + " refuses shared and detached asset storage", async () => {
    const f = await fixture();
    const detached = new Uint8Array([1]);
    structuredClone(detached.buffer, { transfer: [detached.buffer] });
    for (const bytes of [detached, new Uint8Array(new SharedArrayBuffer(1))]) {
      await assert.rejects(f.api[method](source, { pdfImages: [{ destination: "image", bytes }] }));
      await assert.rejects(f.api[method](source, { fontAssets: [{ slot: "body-regular", bytes }] }));
    }
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  });
  test(method + " bounds individual and combined assets before copying", async () => {
    const f = await fixture(), payload = new Uint8Array(32 * 1024 * 1024 + 1);
    await assert.rejects(f.api[method](source, { pdfImages: [{ destination: "big", bytes: payload }] }), /32 MiB/);
    const exact = payload.subarray(0, 32 * 1024 * 1024);
    await assert.rejects(f.api[method](source, {
      pdfImages: Array.from({ length: 4 }, (_, index) => ({ destination: String(index), bytes: exact })),
      fontAssets: [{ slot: "body-regular", bytes: new Uint8Array([1]) }],
    }), /128 MiB combined/);
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  });
  test(method + " captures exact image and font views without detaching caller storage", async () => {
    const hold = gate(), f = await fixture({ hold });
    const image = new Uint8Array([91, 1, 2, 3, 92]), font = new Uint8Array([93, 4, 5, 94]);
    const pending = f.api[method](source, {
      pdfImages: [{ destination: "image", bytes: new DataView(image.buffer, 1, 3) }],
      fontAssets: [{ slot: "body-regular", bytes: font.subarray(1, 3), weight: 620 }],
    });
    image.fill(9); font.fill(8); hold.resolve();
    const result = await pending, args = f.calls[0].args;
    assert.deepEqual([...args[method === "renderHtml" ? 14 : 9]], [1, 2, 3]);
    assert.deepEqual([...args[method === "renderHtml" ? 7 : 11]], [4, 5]);
    assert.equal(image.byteLength, 5); assert.equal(font.byteLength, 4);
    assert.equal(result.sourceLength, utf8(source).length);
    assert.deepEqual(result.diagnostics, JSON.parse(JSON.stringify(diagnostics)));
  });
}

test("all PDF routes enforce the same ordinary publication admission", async () => {
  const f = await fixture();
  const routes = [{}, { page: { size: "a4" } }, { running: { footer: { center: "{page}" } } },
    { running: { header: { image: { dest: "logo" } } } }, { baselineGridPt: 12 },
    { pdfA: "2b" }, { profile: "commonmark-gfm" }];
  for (const options of routes) {
    await assert.rejects(f.api.renderPdf("\ud800", options), /unpaired surrogate/);
    await assert.rejects(f.api.renderPdf(source, { ...options,
      pdfImages: [{ destination: "same", bytes: new Uint8Array([1]) },
        { destination: "same", bytes: new Uint8Array([2]) }] }), /unique/);
  }
  assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
});

test("asset admission uses intrinsic view ranges without invoking shadowed metadata", async () => {
  for (const method of ["renderHtml", "renderPdf"]) {
    const f = await fixture(), backing = new Uint8Array([91, 1, 2, 3, 92]);
    const image = backing.subarray(1, 4), font = new DataView(backing.buffer, 2, 2);
    for (const view of [image, font]) for (const key of ["buffer", "byteOffset", "byteLength", "length"]) {
      Object.defineProperty(view, key, { get() { assert.fail("shadowed view metadata must not run"); } });
    }
    Object.defineProperty(image, Symbol.iterator, { get() { assert.fail("custom byte iteration must not run"); } });
    await f.api[method](source, { pdfImages: [{ destination: "image", bytes: image }],
      fontAssets: [{ slot: "body-regular", bytes: font }] });
    const args = f.calls[0].args;
    assert.deepEqual([...args[method === "renderHtml" ? 14 : 9]], [1, 2, 3]);
    assert.deepEqual([...args[method === "renderHtml" ? 7 : 11]], [2, 3]);
  }
});

test("shadowed view lengths cannot bypass publication asset budgets", async () => {
  const payload = new Uint8Array(32 * 1024 * 1024 + 1);
  Object.defineProperty(payload, "byteLength", { value: 1 });
  Object.defineProperty(payload, "buffer", { value: new ArrayBuffer(1) });
  for (const method of ["renderHtml", "renderPdf"]) {
    const f = await fixture();
    await assert.rejects(f.api[method](source, {
      pdfImages: [{ destination: "image", bytes: payload }],
    }), /32 MiB/);
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  }
});
