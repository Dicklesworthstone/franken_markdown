// Production facade routing against explicit generated-binding doubles. The
// Rust source-binding tests separately exercise the real native renderers.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { SourceTextModule, SyntheticModule } from "node:vm";
import { normalizeSmartPunctuation, smartPunctuationReceipt } from "./render_typography.mjs";

const utf8 = value => new TextEncoder().encode(value);
const routes = [
  { method: "renderHtml", format: "html", binding: "renderHtmlConfiguredSource", count: 25, profile: 21, appearance: 23, images: 13 },
  { method: "renderPdf", format: "pdf", binding: "renderPdfConfiguredSource", count: 42, profile: 39, appearance: 40, images: 8 },
  { method: "renderSvg", format: "svg", binding: "renderSvgConfiguredSource", count: 19, profile: 14, appearance: 17, images: 5 },
  { method: "renderEpub", format: "epub", binding: "renderEpubConfiguredSource", count: 23, profile: 19, appearance: 21, images: 9 },
];
function gate() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}
async function fixture({ source = true, short = false, hold } = {}) {
  const calls = [];
  let inits = 0, frees = 0;
  const render = (name, format, count) => {
    const binding = (...args) => {
      calls.push({ name, args });
      return {
        format, extension: format === "interactive-html" ? "html" : format,
        mimeType: { html: "text/html; charset=utf-8", pdf: "application/pdf", svg: "image/svg+xml",
          epub: "application/epub+zip", "interactive-html": "text/html; charset=utf-8" }[format],
        sourceLength: utf8(args[0]).length, bytes: utf8(`binding-double:${name}`),
        diagnosticsJson: () => "[]", free() { frees++; },
      };
    };
    Object.defineProperty(binding, "length", { value: count });
    return binding;
  };
  const bindings = { default() { inits++; return hold?.promise ?? Promise.resolve(); },
    accessibilityAudit() {}, capabilities() {}, documentStats() {}, searchIndex() {},
    renderSemanticDiffHtml() {}, semanticDiff() {},
  };
  for (const [name, format, count] of [
    ["renderHtmlConfiguredAdvanced", "html", 21],
    ["renderPdfConfiguredMulti", "pdf", 28],
    ["renderPdfConfiguredPage", "pdf", 29],
    ["renderPdfConfiguredArchival", "pdf", 39],
    ["renderSvgConfigured", "svg", 5],
    ["renderSvgConfiguredResources", "svg", 14],
    ["renderEpubConfigured", "epub", 6],
    ["renderEpubConfiguredAdvanced", "epub", 19],
    ["renderInteractiveHtmlConfigured", "interactive-html", 6],
    ["renderInteractiveHtmlConfiguredAdvanced", "interactive-html", 20],
  ]) bindings[name] = render(name, format, count);
  if (source) for (const route of routes)
    bindings[route.binding] = render(route.binding, route.format, route.count - Number(short));
  const native = new SyntheticModule(Object.keys(bindings), function() {
    for (const [name, value] of Object.entries(bindings)) this.setExport(name, value);
  });
  const helpers = new Map();
  for (const file of ["pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    helpers.set(`./${file}`, new SourceTextModule(await readFile(new URL(file, import.meta.url), "utf8")));
  const module = new SourceTextModule(await readFile(new URL("franken_markdown.js", import.meta.url), "utf8"));
  await module.link(name => name === "./pkg/franken_markdown.js" ? native : helpers.get(name));
  await module.evaluate();
  return { api: module.namespace, calls, get inits() { return inits; }, get frees() { return frees; } };
}

test("smart punctuation accepts only boolean values without coercion", () => {
  for (const value of [undefined, false]) assert.equal(normalizeSmartPunctuation(value), false);
  assert.equal(normalizeSmartPunctuation(true), true);
  for (const value of [null, 0, 1, "true", "false", [], {}, { valueOf() { assert.fail("coercion"); } }])
    assert.throws(() => normalizeSmartPunctuation(value), { code: "INVALID_OPTIONS" });
});

for (const route of routes) {
  test(`${route.format} executes the source binding with captured dialect and appearance`, async () => {
    const f = await fixture(), markdown = '"café" -- \\"literal\\" &quot;entity&quot;...';
    for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
      const output = await f.api[route.method](markdown, { smartPunctuation: true, profile, appearance: "charcoal" });
      const call = f.calls.at(-1);
      assert.equal(call.name, route.binding); assert.equal(call.args.length, route.count);
      assert.equal(call.args[0], markdown); assert.equal(call.args.at(-1), true);
      assert.equal(call.args[route.profile], profile); assert.equal(call.args[route.appearance], "charcoal");
      assert.equal(output.smartPunctuation, true); assert.equal(output.profile, profile);
      assert.equal(output.appearance, "charcoal"); assert.equal(Object.isFrozen(output), true);
      assert.equal(output.sourceLength, utf8(markdown).length);
    }
    assert.equal(f.frees, 3);
  });

  for (const warm of [false, true]) test(`${route.format} owns punctuation, source and exact image ranges before ${warm ? "warm" : "cold"} await`, async () => {
    const hold = warm ? undefined : gate(), f = await fixture({ hold });
    if (warm) await f.api.init();
    let enabled = true, reads = 0, source = '"before" --';
    const backing = Uint8Array.of(90, 1, 2, 91);
    const options = { get smartPunctuation() { reads++; return enabled; },
      pdfImages: [{ destination: "diagram", bytes: backing.subarray(1, 3) }] };
    const pending = f.api[route.method]({ toString: () => source }, options);
    enabled = false; source = '"after"'; backing.fill(9); options.pdfImages[0].destination = "later";
    assert.equal(f.calls.length, 0); hold?.resolve();
    const output = await pending, call = f.calls[0];
    assert.equal(reads, 1); assert.equal(output.smartPunctuation, true);
    assert.equal(call.args[0], '"before" --'); assert.equal(call.args.at(-1), true);
    assert.deepEqual([...call.args[route.images]], ["diagram"]);
    assert.deepEqual([...call.args[route.images + 1]], [1, 2]);
  });

  test(`${route.format} rejects invalid punctuation before source, assets or initialization`, async () => {
    const f = await fixture();
    for (const value of [null, 0, 1, "true", [], {}])
      await assert.rejects(f.api[route.method]({ toString() { assert.fail("source coercion"); } }, {
        smartPunctuation: value, get pdfImages() { assert.fail("asset access"); },
      }), { code: "INVALID_OPTIONS" });
    assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  });

  test(`${route.format} refuses missing or truncated source bindings before work`, async () => {
    for (const config of [{ source: false }, { short: true }]) {
      const f = await fixture(config);
      await assert.rejects(f.api[route.method]({ toString() { assert.fail("source coercion"); } }, {
        smartPunctuation: true, get pdfImages() { assert.fail("asset access"); },
      }), { code: "UNSUPPORTED_WASM_PACKAGE" });
      assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
    }
  });

  test(`${route.format} false and omission retain exact legacy calls without new exports`, async () => {
    const f = await fixture({ source: false });
    const original = await f.api[route.method]("source"), call = f.calls.at(-1);
    for (const value of [undefined, false]) {
      const output = await f.api[route.method]("source", { smartPunctuation: value });
      assert.deepEqual(f.calls.at(-1), call); assert.deepEqual(output.bytes, original.bytes);
      assert.equal(Object.hasOwn(output, "smartPunctuation"), false);
    }
  });
}

test("source punctuation composes with publication metadata, navigation and archival PDF", async () => {
  const f = await fixture();
  const html = await f.api.renderHtml("source", { smartPunctuation: true, author: "Author", fontEmbedding: "full", toc: true, tocDepth: 2 });
  assert.deepEqual(f.calls.at(-1).args.slice(17), [true, 2, undefined, "full", undefined, "Author", undefined, true]);
  assert.equal(html.smartPunctuation, true);
  const pdf = await f.api.renderPdf("source", { smartPunctuation: true, pdfA: "2b", pdfAStrict: true,
    page: { size: "a4" }, running: { footer: { center: "{page}" } }, footnoteBacklinks: true });
  const args = f.calls.at(-1).args;
  assert.equal(args[27].length, 6); assert.ok(args[28].includes("{page}"));
  assert.equal(args[35], "footnote-backlinks"); assert.equal(args[36], "2b"); assert.equal(args[37], true);
  assert.equal(pdf.pdfA, "2b"); assert.equal(pdf.pdfAStrict, true); assert.equal(pdf.smartPunctuation, true);
  await f.api.renderSvg("source", { smartPunctuation: true, toc: true, tocDepth: 2 });
  assert.deepEqual(f.calls.at(-1).args.slice(14), [undefined, true, 2, undefined, true]);
  await f.api.renderEpub("source", { smartPunctuation: true, author: "Author", fontEmbedding: "full" });
  assert.deepEqual(f.calls.at(-1).args.slice(18), ["full", undefined, "Author", undefined, true]);
});

test("editable HTML refuses true before source work and preserves explicit false", async () => {
  const f = await fixture();
  await assert.rejects(f.api.renderInteractiveHtml({ toString() { assert.fail("source coercion"); } }, {
    smartPunctuation: true,
  }), { code: "INVALID_OPTIONS" });
  assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
  await f.api.renderInteractiveHtml("source"); const original = f.calls.at(-1);
  await f.api.renderInteractiveHtml("source", { smartPunctuation: false });
  assert.deepEqual(f.calls.at(-1), original);
});

test("punctuation receipts cannot be omitted, forged, inherited or accessed through getters", () => {
  assert.deepEqual(smartPunctuationReceipt({}, false), {});
  assert.deepEqual(smartPunctuationReceipt({ smartPunctuation: true }, true), { smartPunctuation: true });
  for (const [report, expected] of [[{}, true], [{ smartPunctuation: false }, true],
    [{ smartPunctuation: "true" }, true], [{ smartPunctuation: true }, false],
    [Object.create({ smartPunctuation: true }), true],
    [{ get smartPunctuation() { assert.fail("getter must not execute"); } }, true]])
    assert.throws(() => smartPunctuationReceipt(report, expected), { code: "UNSUPPORTED_WASM_PACKAGE" });
});


test("browser book PDF refuses punctuation before source access", async () => {
  const f = await fixture();
  await assert.rejects(f.api.renderBookPdf({ get length() { assert.fail("book source access"); } }, {
    smartPunctuation: true,
  }), { code: "INVALID_OPTIONS" });
  assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
});
