// Real worker_threads and the production transport, with named renderer doubles.
// Native color output is tested at the Rust ABI; this exercises admission,
// captured options, receipts and owned report/document transfer.
import assert from "node:assert/strict";
import test from "node:test";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";
import { createWorkerRenderer, installDocumentWorker } from "./document_worker.mjs";
import { createWorkerFlowSessionWith } from "./flow_worker_session.mjs";
import { verificationEndpoint } from "./tests/flow_pdf_verification_transport.mjs";

const palettes = ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"];
const formats = {
  html: ["renderHtml", "text/html; charset=utf-8", "html"],
  pdf: ["renderPdf", "application/pdf", "pdf"],
  svg: ["renderSvg", "image/svg+xml", "svg"],
  epub: ["renderEpub", "application/epub+zip", "epub"],
};
const documentFormats = {...formats, "interactive-html": ["renderInteractiveHtml", "text/html; charset=utf-8", "html"]};
const utf8 = text => new TextEncoder().encode(text);
const parse = value => JSON.parse(new TextDecoder().decode(value.bytes));
function endpoint(url, data = {}, alter) {
  const thread = new Worker(url, { workerData: data }), listeners = new Map();
  return {
    postMessage(value, transfer) { thread.postMessage(value, transfer); },
    terminate() { return thread.terminate(); },
    addEventListener(type, callback) {
      const listener = value => {
        if (type === "message" && value.ok) alter?.(value);
        callback(type === "message" ? { data: value } : value);
      };
      listeners.set(callback, listener); thread.on(type, listener);
    },
    removeEventListener(type, callback) { thread.off(type, listeners.get(callback)); listeners.delete(callback); },
  };
}
if (!isMainThread) {
  const listeners = new Map();
  const port = {
    postMessage(value, transfer) { parentPort.postMessage(value, transfer); },
    addEventListener(type, callback) {
      const listener = data => callback({ data }); listeners.set(callback, listener); parentPort.on(type, listener);
    },
    removeEventListener(type, callback) { parentPort.off(type, listeners.get(callback)); },
  };
  const receipt = options => options.appearance === undefined || workerData.receipt === "missing" ? {}
    : { appearance: workerData.receipt === "wrong" ? "light" : options.appearance };
  installDocumentWorker(port, async () => ({
    ...Object.fromEntries(Object.entries(documentFormats).map(([format, [method, mimeType, extension]]) => [method,
      async (source, options) => ({ format, mimeType, extension, sourceLength: utf8(source).length,
        bytes: utf8(JSON.stringify({ source, options })), diagnostics: [], ...receipt(options),
        ...(options.profile === undefined ? {} : { profile: options.profile }) })])),
    async verifyPdf(source, options) {
      return { schema_version: "1", target: "pdf", verdict: "clean", page_count: 0,
        digest: "fnv1a64:0123456789abcdef", anchors: { resolved: 0, unresolved: [] },
        findings: [], pages: [], ...receipt(options),
        ...(options.profile === undefined ? {} : { profile: options.profile }) };
    },
  }));
} else {
  function document(t, data = {}, alter) {
    const api = createWorkerRenderer({ timeoutMs: 30000,
      workerFactory: () => endpoint(new URL(import.meta.url), data, alter) });
    t.after(() => api.dispose()); return api;
  }
  async function flow(t, data = {}, alter) {
    const api = await createWorkerFlowSessionWith(
      () => endpoint(new URL("./tests/flow_export_worker_fixture.mjs", import.meta.url), data, alter),
      "# Source é", { font: "serif" }, { timeoutMs: 30000 });
    t.after(() => api.dispose()); return api;
  }

  test("document worker applies every palette to all supported formats and verification", async t => {
    const api = document(t);
    for (const appearance of palettes) {
      for (const [format, [method]] of Object.entries(documentFormats)) {
        const value = await api[method]("# Source é", { appearance });
        assert.equal(value.format, format); assert.equal(value.appearance, appearance);
        assert.equal(parse(value).options.appearance, appearance);
      }
      const verified = await api.verifyPdf("# Source é", { appearance, profile: "commonmark-gfm" });
      assert.equal(verified.appearance, appearance); assert.equal(verified.profile, "commonmark-gfm");
      assert.equal(verified.digest, "fnv1a64:0123456789abcdef");
    }
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });

  test("document publication snapshots independent target palettes before queueing", async t => {
    const api = document(t), html = { appearance: "charcoal" }, pdf = { appearance: "high-contrast-light" };
    const pending = api.publish("# Publication", [{ format: "html", options: html }, { format: "pdf", options: pdf }]);
    html.appearance = "light"; pdf.appearance = "dark";
    const result = await pending;
    assert.deepEqual(result.outputs.map(output => output.appearance), ["charcoal", "high-contrast-light"]);
    assert.deepEqual(result.outputs.map(output => parse(output).options.appearance), ["charcoal", "high-contrast-light"]);
    const omitted = await api.renderHtml("legacy");
    assert.equal(Object.hasOwn(omitted, "appearance"), false);
  });

  test("invalid document palettes fail before a worker starts", async () => {
    let starts = 0;
    const api = createWorkerRenderer({ workerFactory() { starts++; throw Error("unexpected worker"); } });
    for (const options of [{ appearance: "Dark" }, { appearance: null },
      { get appearance() { assert.fail("appearance getter must not execute"); } }])
      for (const method of ["renderPdf", "renderInteractiveHtml"])
        await assert.rejects(api[method]("# A", options), { code: "INVALID_OPTIONS" });
    assert.equal(starts, 0); api.dispose();
  });

  for (const receipt of ["missing", "wrong"]) test(`document worker refuses ${receipt} renderer appearance receipts`, async t => {
    await assert.rejects(document(t, { receipt }).renderPdf("# A", { appearance: "dark" }),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
    await assert.rejects(document(t, { receipt }).renderInteractiveHtml("# A", { appearance: "dark" }),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
    await assert.rejects(document(t, { receipt }).verifyPdf("# A", { appearance: "dark" }),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
  });

  test("document worker captures an editable palette with grammar, resources and other publication targets", async t => {
    const api = document(t), image = Uint8Array.of(1, 2, 3), font = Uint8Array.of(4, 5, 6);
    const options = {appearance: "charcoal", profile: "commonmark-gfm", toc: true, htmlFontFormat: "woff2",
      pdfImages: [{destination: "chart.png", bytes: image}], fontAssets: [{slot: "body-regular", bytes: font}]};
    const pending = api.publish("# Owned source", [{format: "interactive-html", options},
      {format: "html", options: {appearance: "high-contrast-dark"}}]);
    options.appearance = "light"; options.profile = "gfm-plus"; image.fill(0); font.fill(0);
    const {outputs} = await pending, editable = outputs[0], captured = parse(editable).options;
    assert.deepEqual(outputs.map(output => output.appearance), ["charcoal", "high-contrast-dark"]);
    assert.equal(editable.profile, "commonmark-gfm"); assert.equal(captured.profile, "commonmark-gfm");
    assert.deepEqual(Object.values(captured.pdfImages[0].bytes), [1, 2, 3]);
    assert.deepEqual(Object.values(captured.fontAssets[0].bytes), [4, 5, 6]);
    assert.equal(captured.htmlFontFormat, "woff2"); assert.equal(captured.toc, true);
    const legacy = await api.renderInteractiveHtml("legacy");
    assert.equal(Object.hasOwn(legacy, "appearance"), false);
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });

  test("document client refuses a worker that forges a different valid appearance", async t => {
    const api = document(t, {}, message => {
      if (message.value?.format === "html") message.value.appearance = "light";
    });
    await assert.rejects(api.renderHtml("# A", { appearance: "dark" }), { code: "WORKER_PROTOCOL_ERROR" });
    assert.equal(api.disposed, true);
  });

  test("Flow worker owns publication palettes and carries them through four export formats", async t => {
    const api = await flow(t), options = { appearance: "charcoal" };
    const pending = api.exportDocument("pdf", options, api.token); options.appearance = "light";
    assert.equal((await pending).appearance, "charcoal");
    for (const appearance of palettes) {
      const outputs = await api.exportDocuments(Object.keys(formats).map(format => ({ format, options: { appearance } })), api.token);
      assert.deepEqual(outputs.map(output => output.appearance), [appearance, appearance, appearance, appearance]);
      assert.ok(outputs.every(output => parse(output).appearance === appearance));
    }
    const omitted = await api.exportDocument("svg", {}, api.token);
    assert.equal(Object.hasOwn(omitted, "appearance"), false);
    assert.equal(api.pendingOperations, 0); assert.equal(api.pendingBytes, 0);
  });

  for (const appearanceReceipt of ["missing", "wrong"]) test(`Flow worker refuses ${appearanceReceipt} exporter appearance receipts`, async t => {
    const api = await flow(t, { appearanceReceipt });
    await assert.rejects(api.exportDocument("html", { appearance: "dark" }, api.token),
      { code: "UNSUPPORTED_WASM_PACKAGE" });
  });

  test("Flow client rejects changed receipts from a worker", async t => {
    const api = await flow(t, {}, message => {
      if (message.value?.format === "html") message.value.appearance = "light";
    });
    await assert.rejects(api.exportDocument("html", { appearance: "dark" }, api.token),
      error => ["UNSUPPORTED_WASM_PACKAGE", "WORKER_PROTOCOL_ERROR"].includes(error.code));
    assert.equal(api.disposed, true);
  });

  test("Flow verification worker carries appearance through report and bounded envelope", async t => {
    const api = await createWorkerFlowSessionWith(() => verificationEndpoint({}), "# Verification",
      { font: "serif", profile: "gfm-plus" }, { timeoutMs: 30000 });
    t.after(() => api.dispose());
    for (const appearance of palettes) {
      const options = { appearance }, pending = api.verifyPdf(options, api.token);
      options.appearance = "light";
      const value = await pending;
      assert.equal(value.appearance, appearance); assert.equal(value.report.appearance, appearance);
      assert.equal(value.report.profile, "gfm-plus"); assert.equal(value.report.digest, "fnv1a64:0123456789abcdef");
    }
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });
}
