// Real facade/worker ownership with injected native doubles; Rust tests cover rendering.
import assert from "node:assert/strict";
import test from "node:test";
import { copyFile, mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";
import { createFlowAdapter, validateCreation } from "./flow_session.mjs";
import { withFlowExports } from "./flow_export.mjs";
import { normalizeFlowRequest } from "./flow_worker_protocol.mjs";
import { createWorkerFlowSessionWith } from "./flow_worker_session.mjs";
import * as fixture from "./tests/flow_authoring_profile_fixture.mjs";

const source = '# "Café"\r\n\r\nIt\'s ready -- really... \\"literal\\" &quot;entity&quot; `--`.\r\n';
const code = expected => error => error.code === expected;
const decode = output => JSON.parse(new TextDecoder().decode(output.bytes));
const fixtureUrl = new URL("./tests/flow_authoring_profile_fixture.mjs", import.meta.url).href;

async function entrypoint(mode = "current") {
  const dir = await mkdtemp(join(tmpdir(), "fmd-flow-smart-"));
  await mkdir(join(dir, "pkg"));
  for (const file of ["flow.js", "flow_session.mjs", "flow_asset_batch.mjs", "flow_export.mjs",
    "flow_raster.mjs", "flow_svg.mjs", "flow_outlines.mjs", "pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    await copyFile(new URL(file, import.meta.url), join(dir, file));
  await writeFile(join(dir, "package.json"), '{"type":"module"}');
  await writeFile(join(dir, "franken_markdown.js"),
    `export async function init() {}\nexport { renderHtml, renderPdf, renderEpub, renderSvg, verifyPdf } from ${JSON.stringify(fixtureUrl)};`);
  await writeFile(join(dir, "pkg", "franken_markdown.js"), `
    import { NativeFlowFixture } from ${JSON.stringify(fixtureUrl)};
    export class FmdFlowSession extends NativeFlowFixture {}
    ${mode === "legacy" ? "FmdFlowSession.withSourceOptions = undefined;" : ""}
    ${mode === "short" ? "FmdFlowSession.withSourceOptions = function(source) { throw Error('must not construct'); };" : ""}
    ${mode === "mismatch" ? `FmdFlowSession.withSourceOptions = function(source, font, width, body, code, leading, profile, smart) {
      const raw = NativeFlowFixture.withSourceOptions(source, font, width, body, code, leading, profile, smart);
      raw.smartPunctuation = false; return raw;
    };` : ""}
  `);
  return import(pathToFileURL(join(dir, "flow.js")));
}

function endpoint(data = {}, tracking = {}) {
  const worker = new Worker(new URL("./tests/flow_authoring_profile_fixture.mjs", import.meta.url), { workerData: data });
  const listeners = new Map();
  worker.on("error", () => {});
  return {
    postMessage(value, transfer) { worker.postMessage(value, transfer); },
    terminate() { tracking.terminated = true; return worker.terminate(); },
    addEventListener(kind, listener) {
      const fn = value => listener(kind === "message" ? { data: value } : { error: value });
      listeners.set(listener, fn); worker.on(kind, fn);
    },
    removeEventListener(kind, listener) { worker.off(kind, listeners.get(listener)); listeners.delete(listener); },
  };
}

test("creation captures explicit true and preserves the legacy option shape", () => {
  const legacy = validateCreation(source), legacyWire = normalizeFlowRequest("create", [source, {}]);
  for (const smartPunctuation of [undefined, false]) {
    assert.deepEqual(validateCreation(source, { smartPunctuation }), legacy);
    assert.deepEqual(normalizeFlowRequest("create", [source, { smartPunctuation }]), legacyWire);
  }
  const options = { smartPunctuation: true, profile: "commonmark-gfm", font: "serif" };
  const capture = validateCreation(source, options), wire = normalizeFlowRequest("create", [source, options]);
  options.smartPunctuation = false;
  assert.equal(capture.smartPunctuation, true); assert.equal(wire[1].smartPunctuation, true);
  assert.equal(capture.profile, "commonmark-gfm");
  assert.equal(Object.hasOwn(capture.layout, "smartPunctuation"), false);
});

test("invalid punctuation policies and accessors refuse before native or worker allocation", async () => {
  const { createFlowSession } = await entrypoint();
  let reads = 0, starts = 0;
  const getter = { get smartPunctuation() { reads++; return true; } };
  const before = fixture.NativeFlowFixture.calls.length;
  for (const options of [...[null, "true", "false", 0, 1, {}, []].map(smartPunctuation => ({ smartPunctuation })),
    getter, Object.create(getter)]) {
    await assert.rejects(createFlowSession(source, options), code("INVALID_OPTIONS"));
    await assert.rejects(createWorkerFlowSessionWith(() => { starts++; }, source, options), code("INVALID_OPTIONS"));
  }
  assert.equal(reads, 0); assert.equal(starts, 0); assert.equal(fixture.NativeFlowFixture.calls.length, before);
});

for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
  test(`direct Flow captures smart punctuation with ${profile ?? "legacy grammar"} across every operation`, async t => {
    const { createFlowSession } = await entrypoint();
    const options = { smartPunctuation: true, profile, font: "serif", viewportWidth: 360 };
    const pending = createFlowSession(source, options);
    options.smartPunctuation = false;
    const api = await pending;
    t.after(() => api.dispose());
    assert.equal(api.smartPunctuation, true);
    assert.deepEqual(fixture.NativeFlowFixture.calls.at(-1), ["source-options", source, "serif", 360, 14, 13, 20, profile, true]);
    for (const read of [() => api.snapshot(), () => api.readingOrder(), () => api.pendingAssets(),
      () => api.hitTest(1, 1, api.token), () => api.selectText(0, 0, 1, api.token)])
      assert.equal(read().smartPunctuation, true);
    api.edit(0, 0, '"Added" --\n\n', { expectedRevision: api.revision });
    api.reflow({ viewportWidth: 640 }, api.token); api.reloadAssets(api.revision);
    assert.equal(api.smartPunctuation, true); assert.equal(api.snapshot().smartPunctuation, true);
    const edited = '"Added" --\n\n' + source;
    assert.equal(api.source, edited);
    for (const format of ["html", "pdf", "epub", "svg"]) {
      const result = await api.exportDocument(format, {}, api.token), captured = decode(result);
      assert.equal(result.smartPunctuation, true); assert.equal(result.profile, profile);
      assert.equal(captured.source, edited); assert.equal(captured.options.smartPunctuation, true);
      await assert.rejects(api.exportDocument(format, { smartPunctuation: false }, api.token), code("INVALID_OPTIONS"));
    }
    const batch = await api.exportDocuments(["html", "pdf", "epub", "svg"].map(format => ({ format })), api.token);
    assert(batch.every(result => result.smartPunctuation === true && decode(result).options.smartPunctuation === true));
    const verified = await api.verifyPdf({}, api.token);
    assert.equal(verified.smartPunctuation, true); assert.equal(verified.report.smartPunctuation, true);
    assert.equal(verified.report.pages[0].runs[0].text, edited);
    assert.equal(verified.sourceLengthBytes, new TextEncoder().encode(edited).length);
    await assert.rejects(api.verifyPdf({ smartPunctuation: false }, api.token), code("INVALID_OPTIONS"));
  });
}

test("omitted and false policies retain legacy constructors, headers and publication arguments", async t => {
  const { createFlowSession } = await entrypoint("legacy");
  for (const smartPunctuation of [undefined, false]) {
    const api = await createFlowSession(source, { smartPunctuation }); t.after(() => api.dispose());
    assert.equal(api.smartPunctuation, false);
    assert.equal(fixture.NativeFlowFixture.calls.at(-1)[0], "legacy");
    assert.equal(Object.hasOwn(api.snapshot(), "smartPunctuation"), false);
    const output = await api.exportDocument("html", {}, api.token);
    assert.equal(Object.hasOwn(output, "smartPunctuation"), false);
    assert.equal(Object.hasOwn(decode(output).options, "smartPunctuation"), false);
    assert.equal(Object.hasOwn((await api.verifyPdf({}, api.token)).report, "smartPunctuation"), false);
  }
});

for (const mode of ["legacy", "short", "mismatch"]) test(`smart Flow refuses ${mode} native bindings`, async () => {
  const { createFlowSession } = await entrypoint(mode), before = fixture.NativeFlowFixture.calls.length;
  await assert.rejects(createFlowSession(source, { smartPunctuation: true }),
    code(mode === "mismatch" ? "INVALID_WASM_RESPONSE" : "UNSUPPORTED_WASM_PACKAGE"));
  if (mode === "mismatch") assert.equal(fixture.NativeFlowFixture.instances.at(-1).frees, 1);
  else assert.equal(fixture.NativeFlowFixture.calls.length, before);
});

test("direct reads and asset inventories refuse missing or changed punctuation acknowledgments", async t => {
  const { createFlowSession } = await entrypoint(), api = await createFlowSession(source, { smartPunctuation: true });
  t.after(() => api.dispose());
  const raw = fixture.NativeFlowFixture.instances.at(-1);
  for (const smartPunctuation of [undefined, false, "true"]) {
    raw.headerOverride = { smartPunctuation };
    for (const read of [() => api.snapshot(), () => api.readingOrder(), () => api.pendingAssets(),
      () => api.hitTest(0, 0, api.token), () => api.selectText(0, 0, 1, api.token)])
      assert.throws(read, code("INVALID_WASM_RESPONSE"));
    raw.headerOverride = undefined;
    raw.inventoryOverride = { smartPunctuation };
    const before = fixture.renderCalls.length;
    await assert.rejects(api.exportDocument("html", {}, api.token), code("INVALID_WASM_RESPONSE"));
    assert.equal(fixture.renderCalls.length, before);
  }
});

test("publication and full verification must independently acknowledge the session policy", async t => {
  const raw = fixture.NativeFlowFixture.withSourceOptions(source, "sans", 800, 14, 13, 20, undefined, true);
  const adapter = createFlowAdapter(raw, undefined, undefined, true);
  const missing = render => async (...args) => { const output = await render(...args); delete output.smartPunctuation; return output; };
  const api = withFlowExports(adapter, { html: missing(fixture.renderHtml), pdf: fixture.renderPdf,
    verifyPdf: missing(fixture.verifyPdf) }, "sans",
  (expected, offset, limit) => JSON.parse(raw.assetInventoryJson(expected.revision, expected.layoutRevision, offset, limit)));
  t.after(() => api.dispose());
  await assert.rejects(api.exportDocument("html", {}, api.token), code("UNSUPPORTED_WASM_PACKAGE"));
  await assert.rejects(api.verifyPdf({}, api.token), code("UNSUPPORTED_WASM_PACKAGE"));
  assert.equal((await api.exportDocument("pdf", {}, api.token)).smartPunctuation, true, "failed publication releases its slot");
});

test("real worker owns smart punctuation before factory reentrancy and retains it through edits and delta reads", async t => {
  const options = { smartPunctuation: true, profile: "commonmark-gfm" };
  const api = await createWorkerFlowSessionWith(() => { options.smartPunctuation = false; return endpoint(); }, source, options);
  t.after(() => api.dispose());
  assert.equal(api.smartPunctuation, true);
  assert.equal((await api.snapshot()).smartPunctuation, true);
  assert.equal((await api.snapshot()).smartPunctuation, true);
  await api.edit(0, 0, '"Edited"\n', { expectedRevision: api.revision });
  await api.reflow({ viewportWidth: 640 }, api.token);
  assert.equal(await api.getSource(), '"Edited"\n' + source);
  for (const format of ["html", "pdf", "epub", "svg"]) {
    const output = await api.exportDocument(format, {}, api.token);
    assert.equal(output.smartPunctuation, true); assert.equal(decode(output).options.smartPunctuation, true);
  }
  const batch = await api.exportDocuments([{ format: "html" }, { format: "pdf" }], api.token);
  assert(batch.every(output => output.smartPunctuation === true));
  const verified = await api.verifyPdf({}, api.token);
  assert.equal(verified.smartPunctuation, true); assert.equal(verified.report.smartPunctuation, true);
});

for (const value of ["missing", false, "true"]) {
  test(`worker startup refuses ${String(value)} punctuation acknowledgment`, async () => {
    const tracking = {};
    await assert.rejects(createWorkerFlowSessionWith(() => endpoint({ punctuationCorruption: { at: "create", value } }, tracking),
      source, { smartPunctuation: true }), code("WORKER_PROTOCOL_ERROR"));
    assert.equal(tracking.terminated, true);
  });
}

for (const at of ["read", "export", "verify"]) test(`worker ${at} refuses a missing source-policy acknowledgment`, async t => {
  const api = await createWorkerFlowSessionWith(() => endpoint({ punctuationCorruption: { at, value: "missing" } }),
    source, { smartPunctuation: true });
  t.after(() => api.dispose());
  await assert.rejects(at === "read" ? api.snapshot() : at === "export" ? api.exportDocument("html", {}, api.token)
    : api.verifyPdf({}, api.token), code("WORKER_PROTOCOL_ERROR"));
  assert.equal(api.disposed, true);
});

test("worker refuses a native session that ignores smart punctuation while literal defaults remain usable", async t => {
  const tracking = {};
  await assert.rejects(createWorkerFlowSessionWith(() => endpoint({ legacyNative: true }, tracking), source,
    { smartPunctuation: true }), code("UNSUPPORTED_WASM_PACKAGE"));
  assert.equal(tracking.terminated, true);
  const api = await createWorkerFlowSessionWith(() => endpoint({ legacyNative: true }), source, { smartPunctuation: false });
  t.after(() => api.dispose());
  assert.equal(api.smartPunctuation, false);
  assert.equal(Object.hasOwn(await api.snapshot(), "smartPunctuation"), false);
  assert.equal(Object.hasOwn(await api.exportDocument("html", {}, api.token), "smartPunctuation"), false);
});
