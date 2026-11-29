// Exercise the production facade against explicit generated-binding doubles.
// Rust tests cover native palette application; these cover compatibility and
// asynchronous ownership without pretending the doubles render documents.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { SourceTextModule, SyntheticModule } from "node:vm";
import { appearanceReceipt, normalizeAppearance } from "./render_typography.mjs";

const palettes = ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"];
const utf8 = text => new TextEncoder().encode(text);
const routes = [
  ["renderHtml", "html", "renderHtmlConfiguredAppearance", 24, "renderHtmlConfiguredAdvanced", 19],
  ["renderPdf", "pdf", "renderPdfConfiguredAppearance", 41, "renderPdfConfiguredMulti", 27],
  ["renderSvg", "svg", "renderSvgConfiguredAppearance", 18, "renderSvgConfiguredResources", 14],
  ["renderEpub", "epub", "renderEpubConfiguredAppearance", 22, "renderEpubConfiguredAdvanced", 18],
  ["verifyPdf", "pdf-verification", "verifyPdfConfiguredAppearance", 39, "verifyPdfConfigured", 38],
  ["renderInteractiveHtml", "interactive-html", "renderInteractiveHtmlConfiguredAppearance", 22, "renderInteractiveHtmlConfigured", 6],
];
const report = () => ({ schema_version: "1", target: "pdf", verdict: "clean", page_count: 0,
  digest: "fnv1a64:0123456789abcdef", anchors: { resolved: 0, unresolved: [] }, findings: [], pages: [] });
function gate() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}
async function fixture({ missing = false, short = false, hold } = {}) {
  const calls = [];
  let inits = 0;
  const render = (name, format, count) => {
    const fn = (...args) => {
      calls.push({ name, args });
      if (format === "pdf-verification") return JSON.stringify(report());
      return { format, extension: format === "interactive-html" ? "html" : format,
        mimeType: { html: "text/html; charset=utf-8", pdf: "application/pdf", svg: "image/svg+xml", epub: "application/epub+zip",
          "interactive-html": "text/html; charset=utf-8" }[format],
        sourceLength: utf8(args[0]).length, bytes: utf8(name), diagnosticsJson: () => "[]", free() {} };
    };
    return Object.defineProperty(fn, "length", { value: count });
  };
  const bindings = { default() { inits++; return hold?.promise ?? Promise.resolve(); },
    accessibilityAudit() {}, capabilities() {}, documentStats() {}, searchIndex() {},
    renderSemanticDiffHtml() {}, semanticDiff() {},
  };
  for (const [name, format, count] of [
    ["renderHtmlConfiguredAdvanced", "html", 21], ["renderPdfConfiguredMulti", "pdf", 28],
    ["renderSvgConfigured", "svg", 5], ["renderSvgConfiguredResources", "svg", 14],
    ["renderEpubConfigured", "epub", 6], ["renderEpubConfiguredAdvanced", "epub", 19],
    ["verifyPdfConfigured", "pdf-verification", 38],
    ["renderInteractiveHtmlConfigured", "interactive-html", 6],
    ["renderInteractiveHtmlConfiguredAdvanced", "interactive-html", 20],
    ["renderInteractiveHtmlConfiguredProfiled", "interactive-html", 21],
  ]) bindings[name] = render(name, format, count);
  if (!missing) for (const [, format, name, count] of routes)
    bindings[name] = render(name, format, count - Number(short));
  const native = new SyntheticModule(Object.keys(bindings), function() {
    for (const [name, value] of Object.entries(bindings)) this.setExport(name, value);
  });
  const helpers = new Map();
  for (const file of ["pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    helpers.set(`./${file}`, new SourceTextModule(await readFile(new URL(file, import.meta.url), "utf8")));
  const module = new SourceTextModule(await readFile(new URL("franken_markdown.js", import.meta.url), "utf8"));
  await module.link(name => name === "./pkg/franken_markdown.js" ? native : helpers.get(name));
  await module.evaluate();
  return { api: module.namespace, calls, get inits() { return inits; } };
}

test("appearance accepts canonical palettes and own, matching receipts only", () => {
  assert.equal(normalizeAppearance(undefined), undefined);
  for (const appearance of palettes) {
    assert.equal(normalizeAppearance(appearance), appearance);
    assert.deepEqual(appearanceReceipt({ appearance }, appearance), { appearance });
  }
  for (const value of [null, "", "Dark", " dark ", "black", false, 1, {}, []])
    assert.throws(() => normalizeAppearance(value), { code: "INVALID_OPTIONS" });
  assert.deepEqual(appearanceReceipt({}, undefined), {});
  for (const value of [{}, { appearance: "light" }, Object.create({ appearance: "dark" }),
    { get appearance() { assert.fail("receipt getter must not execute"); } }])
    assert.throws(() => appearanceReceipt(value, "dark"), { code: "UNSUPPORTED_WASM_PACKAGE" });
  assert.throws(() => appearanceReceipt({ appearance: "auto" }, undefined), { code: "UNSUPPORTED_WASM_PACKAGE" });
});

for (const [method, format, binding, count, legacy, oldCount] of routes) {
  test(`${method} sends each explicit palette through its complete additive ABI`, async () => {
    const f = await fixture();
    for (const appearance of palettes) {
      const output = await f.api[method]("# Palette é", { appearance });
      const call = f.calls.at(-1);
      assert.equal(call.name, binding);
      assert.equal(call.args.length, count);
      assert.equal(call.args.at(-1), appearance);
      assert.equal(output.appearance, appearance);
      assert.equal(Object.isFrozen(output), true);
      if (format === "pdf-verification") assert.equal(output.digest, report().digest);
      else assert.equal(output.format, format);
    }
  });
  test(`${method} omission and explicit undefined keep the exact legacy invocation`, async () => {
    const f = await fixture({ missing: true });
    const first = await f.api[method]("# Old", {}), before = f.calls.at(-1);
    const second = await f.api[method]("# Old", { appearance: undefined }), after = f.calls.at(-1);
    assert.equal(before.name, legacy);
    assert.equal(before.args.length, oldCount);
    assert.deepEqual(before, after);
    assert.equal(Object.hasOwn(first, "appearance"), false);
    assert.equal(Object.hasOwn(second, "appearance"), false);
  });
  test(`${method} refuses old bindings before initialization or payload reads`, async () => {
    for (const setup of [{ missing: true }, { short: true }]) {
      const f = await fixture(setup);
      for (const appearance of ["auto", "dark"])
        await assert.rejects(f.api[method]({ toString() { assert.fail("source read"); } }, {
          appearance, pdfImages: [{ destination: "logo", bytes: { get byteLength() { assert.fail("asset bytes read"); } } }],
        }), { code: "UNSUPPORTED_WASM_PACKAGE" });
      assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
    }
  });
  test(`${method} rejects noncanonical palettes before source or resources`, async () => {
    const f = await fixture();
    await assert.rejects(f.api[method]({ toString() { assert.fail("source read"); } }, {
      appearance: "DARK", pdfImages: [{ get destination() { assert.fail("asset read"); } }],
    }), { code: "INVALID_OPTIONS" });
    assert.equal(f.inits, 0);
  });
  for (const warm of [false, true]) test(`${method} captures appearance before ${warm ? "warm" : "cold"} init yields`, async () => {
    const hold = warm ? undefined : gate(), f = await fixture({ hold });
    if (warm) await f.api.init();
    const options = { appearance: "charcoal" };
    const pending = f.api[method]("# Captured", options);
    options.appearance = "light";
    hold?.resolve();
    assert.equal((await pending).appearance, "charcoal");
    assert.equal(f.calls.at(-1).args.at(-1), "charcoal");
  });
}

test("appearance composes with author metadata, grammar, navigation and full web fonts", async () => {
  const f = await fixture();
  const options = { appearance: "high-contrast-dark", profile: "commonmark-gfm", font: "serif",
    darkMode: "disabled", title: "Title", author: "Author", lang: "fr", toc: true, tocDepth: 3,
    fontEmbedding: "full", htmlFontFormat: "woff2", customCss: ".fmd{font-size:12pt}" };
  await f.api.renderHtml("# A", options);
  let args = f.calls.at(-1).args;
  assert.deepEqual([args[1], args[2], args[3], args[16], args[17], args[18], ...args.slice(19)],
    ["serif", "disabled", "Title", "fr", true, 3, "woff2", "full", "commonmark-gfm", "Author", "high-contrast-dark"]);
  await f.api.renderEpub("# A", options);
  args = f.calls.at(-1).args;
  assert.deepEqual([args[1], args[2], args[3], args[4], args[7], args[8], ...args.slice(18)],
    ["serif", "disabled", "Title", "fr", true, 3, "full", "commonmark-gfm", "Author", "high-contrast-dark"]);
  await f.api.renderSvg("# A", { appearance: "charcoal", profile: "gfm-plus", toc: true, tocDepth: 4 });
  assert.deepEqual(f.calls.at(-1).args.slice(14), ["gfm-plus", true, 4, "charcoal"]);
});

test("PDF appearance retains paper, running bands, typography, grid and archival policy", async () => {
  const f = await fixture(), image = Uint8Array.of(1, 2, 3), font = Uint8Array.of(4, 5, 6);
  const options = { appearance: "high-contrast-light", profile: "commonmark-gfm", font: "serif",
    page: { size: "a4" }, running: { header: { center: "{title}", image: { dest: "logo" } } },
    baselineGridPt: 12, typography: { lineHeight: 1.6 }, pdfA: "2b", pdfAStrict: true,
    pdfImages: [{ destination: "logo", bytes: image }], fontAssets: [{ slot: "body-regular", bytes: font }] };
  const pending = f.api.renderPdf("# Print", options);
  image.fill(0); font.fill(0);
  const output = await pending, args = f.calls.at(-1).args;
  assert.deepEqual([...args[9]], [1, 2, 3]); assert.deepEqual([...args[11]], [4, 5, 6]);
  assert.ok(args[27].length > 0); assert.ok(args[28].includes("{title}"));
  assert.deepEqual(args[32], ["logo", ""]); assert.match(args[35], /line-height=1.6/);
  assert.deepEqual(args.slice(36), ["2b", true, 12, "commonmark-gfm", "high-contrast-light"]);
  assert.equal(output.pdfA, "2b"); assert.equal(output.pdfAStrict, true);
  const { pdfA, pdfAStrict, ...verifyOptions } = options;
  await f.api.verifyPdf("# Print", verifyOptions);
  assert.deepEqual(f.calls.at(-1).args.slice(36), [12, "commonmark-gfm", "high-contrast-light"]);
});

test("legacy root book entry points reject explicit unsupported palettes", async () => {
  const f = await fixture();
  for (const method of ["renderBookPdf", "renderBookSite"])
    await assert.rejects(f.api[method]([], { appearance: "auto" }), { code: "UNSUPPORTED_WASM_PACKAGE" });
  assert.equal(f.inits, 0); assert.equal(f.calls.length, 0);
});
