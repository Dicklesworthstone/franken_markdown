// Real owned-worker and batch transports. Rendering is an explicit boundary
// double; native source/escape/rendering parity lives in the Rust ABI tests.
import assert from "node:assert/strict";
import test from "node:test";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { createWorkerRenderer, installDocumentWorker } from "./document_worker.mjs";
import { createBatchIterator } from "./document_batch.mjs";
import { normalizePdfVerificationOptions } from "./render_typography.mjs";

const encode = value => new TextEncoder().encode(value);
const formats = {
  html: ["renderHtml", "text/html; charset=utf-8"],
  pdf: ["renderPdf", "application/pdf"],
  svg: ["renderSvg", "image/svg+xml"],
  epub: ["renderEpub", "application/epub+zip"],
};
const source = '"café" -- \\"literal\\" &quot;entity&quot;...\r\n';

function renderers(data = {}) {
  return Object.fromEntries(Object.entries(formats).map(([format, [method, mimeType]]) => [method,
    async (markdown, options) => {
      const output = { format, mimeType, extension: format, sourceLength: encode(markdown).length,
        bytes: encode(JSON.stringify({ markdown, options }, (_key, value) => value instanceof Uint8Array ? [...value] : value)),
        diagnostics: [{ severity: "warning", start: 0, end: 0, scope: "document", code: "fixture", message: "boundary double" }],
      };
      if (options.profile !== undefined) output.profile = options.profile;
      if (options.appearance !== undefined) output.appearance = options.appearance;
      if (options.pdfA === "2b") Object.assign(output, { pdfA: "2b", pdfAStrict: options.pdfAStrict });
      const mode = !data.target || data.target === format ? data.nativeMode : undefined;
      if (options.smartPunctuation === true && mode !== "omit") output.smartPunctuation = true;
      if (mode === "false") output.smartPunctuation = false;
      if (mode === "invalid") output.smartPunctuation = "true";
      if (mode === "unexpected") output.smartPunctuation = true;
      if (mode === "accessor") Object.defineProperty(output, "smartPunctuation", {
        get() { throw new Error("receipt accessor must not execute"); },
      });
      return output;
    },
  ]));
}

if (!isMainThread) {
  const listeners = new Map();
  const endpoint = {
    addEventListener(type, listener) {
      const wrapped = data => listener({ data }); listeners.set(listener, wrapped); parentPort.on(type, wrapped);
    },
    removeEventListener(type, listener) { parentPort.off(type, listeners.get(listener)); listeners.delete(listener); },
    postMessage(message, transfer) {
      if (message.ok && workerData.wireMode) {
        const outputs = message.value?.outputs ?? [message.value];
        for (const output of outputs) if (output?.format && (!workerData.target || output.format === workerData.target)) {
          if (workerData.wireMode === "omit") delete output.smartPunctuation;
          else output.smartPunctuation = workerData.wireMode === "unexpected";
        }
      }
      parentPort.postMessage(message, transfer);
    },
  };
  installDocumentWorker(endpoint, async () => renderers(workerData));
} else {
  function endpoint(data = {}) {
    const worker = new Worker(new URL(import.meta.url), { workerData: data }), listeners = new Map();
    return {
      addEventListener(type, listener) {
        const wrapped = data => listener(type === "message" ? { data } : data);
        listeners.set(listener, wrapped); worker.on(type, wrapped);
      },
      removeEventListener(type, listener) { worker.off(type, listeners.get(listener)); listeners.delete(listener); },
      postMessage(data, transfer) { worker.postMessage(data, transfer); },
      terminate() { return worker.terminate(); },
    };
  }
  function document(t, data = {}) {
    const api = createWorkerRenderer({ workerFactory: () => endpoint(data), timeoutMs: 5000 });
    t.after(() => api.dispose()); return api;
  }

  test("all document formats retain captured source-aware punctuation and exact resources", async t => {
    const api = document(t), backing = Uint8Array.of(90, 1, 2, 91);
    const options = { smartPunctuation: true, profile: "commonmark-gfm", appearance: "charcoal",
      pdfImages: [{ destination: "diagram", bytes: backing.subarray(1, 3) }] };
    const pending = Object.keys(formats).map(format => api.render(format, source, options));
    options.smartPunctuation = false; options.profile = "gfm-plus"; backing.fill(9);
    for (const output of await Promise.all(pending)) {
      assert.equal(output.smartPunctuation, true); assert.equal(Object.isFrozen(output), true);
      assert.equal(output.sourceLength, encode(source).length);
      assert.equal(output.profile, "commonmark-gfm"); assert.equal(output.appearance, "charcoal");
      const captured = JSON.parse(output.text());
      assert.equal(captured.markdown, source); assert.equal(captured.options.smartPunctuation, true);
      assert.deepEqual(captured.options.pdfImages, [{ destination: "diagram", bytes: [1, 2] }]);
      assert.equal(output.diagnostics[0].code, "fixture"); assert.equal(output.blob().size, output.bytes.length);
    }
    assert.equal(api.pendingBytes, 0); assert.equal(backing.byteLength, 4);
  });

  test("false and omission need no punctuation receipt on an older renderer", async t => {
    const api = document(t, { nativeMode: "omit" });
    for (const smartPunctuation of [undefined, false]) for (const format of Object.keys(formats)) {
      const output = await api.render(format, source, { smartPunctuation });
      assert.equal(Object.hasOwn(output, "smartPunctuation"), false);
    }
    assert.equal(api.pendingBytes, 0);
  });

  test("mixed publication targets retain each captured punctuation policy and archival receipt", async t => {
    const api = document(t), targets = [
      { format: "html", options: { smartPunctuation: true } },
      { format: "pdf", options: { smartPunctuation: true, pdfA: "2b", pdfAStrict: true } },
      { format: "svg", options: { smartPunctuation: false } },
      { format: "epub", options: {} },
    ];
    const pending = api.publish(source, targets);
    for (const target of targets) target.options.smartPunctuation = !target.options.smartPunctuation;
    const publication = await pending;
    assert.deepEqual(publication.outputs.map(output => output.smartPunctuation), [true, true, undefined, undefined]);
    assert.equal(publication.outputs[1].pdfA, "2b"); assert.equal(publication.outputs[1].pdfAStrict, true);
    assert.equal(publication.totalBytes, publication.outputs.reduce((sum, output) => sum + output.bytes.length, 0));
    assert.equal(api.pendingBytes, 0);
  });

  for (const nativeMode of ["omit", "false", "invalid", "accessor"])
    test(`worker refuses native ${nativeMode} acknowledgment for requested punctuation`, async t => {
      const api = document(t, { nativeMode });
      await assert.rejects(api.render("html", source, { smartPunctuation: true }), { code: "UNSUPPORTED_WASM_PACKAGE" });
      assert.equal(api.pendingBytes, 0);
    });

  test("worker refuses an unsolicited punctuation policy", async t => {
    const api = document(t, { nativeMode: "unexpected" });
    await assert.rejects(api.render("html", source, { smartPunctuation: false }), { code: "UNSUPPORTED_WASM_PACKAGE" });
  });

  for (const wireMode of ["omit", "false"])
    test(`client refuses ${wireMode} punctuation receipts after transfer`, async t => {
      const api = document(t, { wireMode });
      await assert.rejects(api.render("html", source, { smartPunctuation: true }), { code: "WORKER_PROTOCOL_ERROR" });
      assert.equal(api.disposed, true); assert.equal(api.pendingBytes, 0);
    });

  test("publication does not expose an edition whose last target silently ignored punctuation", async t => {
    const api = document(t, { nativeMode: "omit", target: "epub" });
    await assert.rejects(api.publish(source, [
      { format: "html", options: { smartPunctuation: true } },
      { format: "epub", options: { smartPunctuation: true } },
    ]), { code: "UNSUPPORTED_WASM_PACKAGE" });
    assert.equal(api.pendingBytes, 0);
  });

  test("publication client checks every transferred target against its captured policy", async t => {
    const api = document(t, { wireMode: "omit", target: "epub" });
    await assert.rejects(api.publish(source, [
      { format: "html", options: { smartPunctuation: true } },
      { format: "epub", options: { smartPunctuation: true } },
    ]), { code: "WORKER_PROTOCOL_ERROR" });
    assert.equal(api.disposed, true);
  });

  test("invalid values and editable HTML true fail before worker construction or asset access", async t => {
    let workers = 0;
    const api = createWorkerRenderer({ workerFactory() { workers++; assert.fail("worker construction"); } });
    t.after(() => api.dispose());
    for (const smartPunctuation of [null, "true", 1, [], {}])
      await assert.rejects(api.render("html", source, { smartPunctuation,
        pdfImages: [{ get bytes() { assert.fail("asset access"); } }],
      }), { code: "INVALID_OPTIONS" });
    await assert.rejects(api.render("interactive-html", source, { smartPunctuation: true }), { code: "INVALID_OPTIONS" });
    await assert.rejects(api.publish(source, [{ format: "html", options: { smartPunctuation: true } },
      { format: "interactive-html", options: { smartPunctuation: true } }]), { code: "INVALID_OPTIONS" });
    assert.equal(workers, 0); assert.equal(api.pendingBytes, 0);
    assert.deepEqual(normalizePdfVerificationOptions({ smartPunctuation: true }), { smartPunctuation: true });
    for (const smartPunctuation of [null, "true", 1, [], {}])
      assert.throws(() => normalizePdfVerificationOptions({ smartPunctuation }), { code: "INVALID_OPTIONS" });
  });

  test("mixed batch jobs preserve punctuation through single documents and complete publications", async t => {
    const job = { source, targets: [
      { format: "html", options: { smartPunctuation: true } },
      { format: "pdf", options: { smartPunctuation: false } },
    ] };
    const stream = createBatchIterator([job,
      { source, format: "epub", options: { smartPunctuation: true } },
    ], { concurrency: 1, worker: { workerFactory: () => endpoint(), timeoutMs: 5000 } }, createWorkerRenderer);
    t.after(() => stream.return());
    const pending = stream.next();
    job.targets[0].options.smartPunctuation = false; job.targets[1].options.smartPunctuation = true;
    const first = (await pending).value;
    assert.equal(first.status, "fulfilled"); assert.deepEqual(first.value.outputs.map(output => output.smartPunctuation), [true, undefined]);
    const second = (await stream.next()).value;
    assert.equal(second.status, "fulfilled"); assert.equal(second.value.smartPunctuation, true);
    assert.equal((await stream.next()).done, true);
  });

  test("batch reports a refused punctuation publication and keeps independent jobs usable", async t => {
    const stream = createBatchIterator([
      { source, targets: [{ format: "html", options: { smartPunctuation: true } }] },
      { source, format: "html", options: { smartPunctuation: false } },
    ], { concurrency: 1, worker: { workerFactory: () => endpoint({ nativeMode: "omit" }), timeoutMs: 5000 } }, createWorkerRenderer);
    t.after(() => stream.return());
    const failed = (await stream.next()).value;
    assert.equal(failed.status, "rejected"); assert.equal(failed.reason.code, "UNSUPPORTED_WASM_PACKAGE");
    const passed = (await stream.next()).value;
    assert.equal(passed.status, "fulfilled"); assert.equal(Object.hasOwn(passed.value, "smartPunctuation"), false);
    assert.equal((await stream.next()).done, true);
  });
}
