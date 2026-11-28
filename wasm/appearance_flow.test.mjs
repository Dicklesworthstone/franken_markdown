import assert from "node:assert/strict";
import test from "node:test";
import { decodeFlowPdfVerification, encodeFlowPdfVerification, normalizeFlowExport,
  normalizeFlowPdfVerification, withFlowExports } from "./flow_export.mjs";
import { createPreviewExport } from "./demo/flow_preview_export.mjs";
import { createVerificationFixture } from "./tests/flow_pdf_verification_fixture.mjs";

const palettes = ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"];
const token = Object.freeze({ revision: "9007199254740993", layoutRevision: "9007199254740997" });
const utf8 = text => new TextEncoder().encode(text);
function gate() { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; }
function fixture({ receipt = "matching", hold } = {}) {
  const calls = [];
  const session = { disposed: false, source: "# Captured é", ...token, token,
    layoutOptions: { viewportWidth: 640, bodySize: 14, codeSize: 13, lineHeight: 20 },
    snapshot() { return { schemaVersion: 1, ...token, offset: 0, total: 0, nextOffset: null, items: [] }; },
    dispose() { this.disposed = true; },
  };
  const renderers = Object.fromEntries(["html", "pdf", "svg", "epub"].map(format => [format,
    async (source, options) => {
      calls.push({ source, options, format });
      if (hold) await hold.promise;
      return { format, mimeType: { html: "text/html; charset=utf-8", pdf: "application/pdf",
        svg: "image/svg+xml", epub: "application/epub+zip" }[format], bytes: utf8(format), diagnostics: [],
        ...(options.appearance === undefined || receipt === "missing" ? {}
          : { appearance: receipt === "wrong" ? "light" : options.appearance }) };
    }]));
  return { calls, session, api: withFlowExports(session, renderers, "serif") };
}

test("Flow publishes all four native formats with each explicit palette", async () => {
  const f = fixture();
  for (const appearance of palettes) {
    const requests = ["html", "pdf", "svg", "epub"].map(format => ({ format, options: { appearance } }));
    const outputs = await f.api.exportDocuments(requests, token);
    assert.deepEqual(outputs.map(output => output.appearance), [appearance, appearance, appearance, appearance]);
    assert.ok(outputs.every(output => Object.isFrozen(output)));
    assert.ok(f.calls.slice(-4).every(call => call.options.appearance === appearance && call.options.font === "serif"));
  }
});

test("Flow owns appearance before export yields and rejects missing or conflicting receipts", async () => {
  const hold = gate(), f = fixture({ hold }), options = { appearance: "charcoal" };
  const pending = f.api.exportDocument("pdf", options, token);
  options.appearance = "light"; hold.resolve();
  assert.equal((await pending).appearance, "charcoal");
  assert.equal(f.calls[0].options.appearance, "charcoal");
  for (const receipt of ["missing", "wrong"])
    await assert.rejects(fixture({ receipt }).api.exportDocument("html", { appearance: "dark" }, token),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
  const omitted = await fixture().api.exportDocument("svg", {}, token);
  assert.equal(Object.hasOwn(omitted, "appearance"), false);
});

test("Flow validates palette data before source capture, asset access or dispatch", async () => {
  const f = fixture();
  for (const format of ["html", "pdf", "svg", "epub"])
    assert.throws(() => normalizeFlowExport(format, { appearance: "Dark" }, token), { code: "INVALID_OPTIONS" });
  assert.throws(() => normalizeFlowPdfVerification({ appearance: "Dark" }, token), { code: "INVALID_OPTIONS" });
  for (const options of [{ appearance: null }, { get appearance() { assert.fail("palette accessor must not run"); } }])
    await assert.rejects(f.api.exportDocument("pdf", options, token), { code: "INVALID_OPTIONS" });
  assert.equal(f.calls.length, 0);
});

test("Flow verification and bounded JSON wire retain matching palette and native digest", async () => {
  const f = createVerificationFixture({}, "# Verify", { profile: "commonmark-gfm" });
  for (const appearance of palettes) {
    const result = await f.api.verifyPdf({ appearance }, f.api.token);
    assert.equal(result.appearance, appearance); assert.equal(result.report.appearance, appearance);
    const wire = encodeFlowPdfVerification(result, f.api.token, undefined, "commonmark-gfm", appearance);
    const owned = decodeFlowPdfVerification(wire, f.api.token, undefined, "commonmark-gfm", appearance);
    assert.equal(owned.appearance, appearance); assert.equal(owned.report.digest, "fnv1a64:0123456789abcdef");
    assert.throws(() => decodeFlowPdfVerification(wire, f.api.token, undefined, "commonmark-gfm", "wrong"),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
    const json = JSON.parse(new TextDecoder().decode(wire.json)); delete json.appearance;
    assert.throws(() => decodeFlowPdfVerification({ ...wire, json: utf8(JSON.stringify(json)) },
      f.api.token, undefined, "commonmark-gfm", appearance), { code: "UNSUPPORTED_WASM_PACKAGE" });
  }
  const missing = createVerificationFixture({ reportFault: "appearance" });
  await assert.rejects(missing.api.verifyPdf({ appearance: "auto" }, missing.api.token),
    { code: "UNSUPPORTED_WASM_PACKAGE" });
});

test("preview publication checks its captured appearance when caller options mutate", async () => {
  const hold = gate(), f = fixture({ hold });
  const state = { disposed: false, session: f.api, status: "ready", source: f.session.source,
    desiredSource: f.session.source, frame: token, epoch: 1, layoutVersion: 1,
    layoutPending: false, imagesBusy: false };
  const publish = createPreviewExport(() => state), options = { appearance: "high-contrast-dark" };
  const pending = publish("html", options, state.source);
  options.appearance = "light"; hold.resolve();
  assert.equal((await pending).appearance, "high-contrast-dark");
});
