import assert from 'node:assert/strict';
import test from 'node:test';
import {Worker} from 'node:worker_threads';
import {createNativeWorkspaceRenderer, bootNativeWorkspace} from './interactive_runtime.mjs';
import {createWorkspacePreviewWorker} from './interactive_preview.mjs';

// Explicit ABI doubles. These execute production adapters and real worker
// threads, not Rust's Markdown parsing or full-content extraction algorithm.
function fixtureBindings() {
  function searchIndexFull(source, profile) {
    if (source === 'block') {
      Atomics.store(globalThis.fixtureLatch, 0, 1);
      Atomics.wait(globalThis.fixtureLatch, 1, 0);
    }
    const report = {schema: 'fmd-search-index-v1', fullContent: true,
      ...(profile === undefined ? {} : {profile}), entries: [
        {kind: 'paragraph', anchor: '', text: source},
        {kind: 'heading', level: 2, anchor: 'constructor', text: 'Code and tables 中𝄞'},
        {kind: 'paragraph', anchor: 'constructor', text: 'a+b [literal] const x = 42;'},
        {kind: 'paragraph', anchor: 'fn-note', text: 'Referenced note'},
      ], additive_field: {retained: true}};
    if (source === 'bad-schema') report.schema = 'old-schema';
    if (source === 'partial') delete report.fullContent;
    if (source === 'wrong-profile') report.profile = profile === 'gfm-plus' ? 'commonmark-gfm' : 'gfm-plus';
    if (source === 'bad-kind') report.entries[0].kind = 'script';
    if (source === 'bad-anchor') report.entries[0].anchor = {};
    if (source === 'bad-text') report.entries[0].text = null;
    if (source === 'bad-level') report.entries[1].level = 7;
    if (source === 'extra-level') report.entries[0].level = 1;
    if (source === 'missing-entries') delete report.entries;
    if (source === 'too-many') report.entries = Array(8 * 1024 * 1024 / 32 + 1).fill({});
    if (source === 'invalid-json') return '{';
    if (source === 'invalid-unicode') return '\ud800';
    if (source === 'oversized') return '中'.repeat(3 * 1024 * 1024);
    if (source === 'non-string') return report;
    return JSON.stringify(report, null, 2);
  }
  function result(mimeType, content) {
    return {mimeType, bytes: new TextEncoder().encode(content),
      diagnosticsJson: () => '[{"message":"preview diagnostic"}]', free() {}};
  }
  return {searchIndexFull, searchIndex() { throw Error('Legacy index must never be used'); },
    renderHtmlConfiguredAdvanced: () => result('text/html', '<html><head></head><body>preview</body></html>'),
    renderPdfConfiguredMulti: () => result('application/pdf', '%PDF-fixture'),
    renderHtmlConfiguredProfiled: Object.defineProperty(() => result('text/html', '<html><head></head><body>preview</body></html>'), 'length', {value: 22}),
    renderPdfConfiguredProfiled: Object.defineProperty(() => result('application/pdf', '%PDF-fixture'), 'length', {value: 40})};
}
const bindingsSource = `const adapter = (${fixtureBindings.toString()})();
export const {searchIndexFull, searchIndex, renderHtmlConfiguredAdvanced, renderPdfConfiguredMulti,
  renderHtmlConfiguredProfiled, renderPdfConfiguredProfiled} = adapter;
export default async function init(input) { await WebAssembly.instantiate(input.module_or_path); }`;
function payload(profile, bindings = bindingsSource) {
  return {version: 1, wasm: 'AGFzbQEAAAA=', bindings,
    options: {font: 'serif', darkMode: 'disabled', fontScale: 1.25, title: 'Search',
      ...(profile === undefined ? {} : {profile})}, images: [], fonts: []};
}
class NodeEndpoint extends EventTarget {
  constructor(source, data, latch) {
    super();
    this.stopped = false;
    this.thread = new Worker(`
      const {parentPort, workerData} = require('node:worker_threads');
      globalThis.fixtureLatch = workerData.latch && new Int32Array(workerData.latch);
      // Only fixture-module transport changes for Node. The serialized worker
      // and renderer factory execute unchanged, including empty real WASM init.
      URL.createObjectURL = () => 'data:text/javascript;base64,' + Buffer.from(workerData.bindings).toString('base64');
      URL.revokeObjectURL = () => {};
      globalThis.self = {postMessage: (data, transfer) => parentPort.postMessage(data, transfer)};
      ${source}
      parentPort.on('message', data => self.onmessage({data}));
    `, {eval: true, workerData: {bindings: data.bindings, latch}});
    this.thread.on('message', data => this.dispatchEvent(new MessageEvent('message', {data})));
    this.thread.on('error', () => this.dispatchEvent(new Event('error')));
    this.thread.on('messageerror', () => this.dispatchEvent(new Event('messageerror')));
  }
  postMessage(data) { this.thread.postMessage(data); }
  terminate() { this.stopped = true; return this.thread.terminate(); }
}
function client(t, data = payload(), config = {}, latch) {
  const endpoints = [];
  const api = createWorkspacePreviewWorker(createNativeWorkspaceRenderer, data, {timeoutMs: 10000,
    workerFactory(source) {
      const endpoint = new NodeEndpoint(source, data, latch); endpoints.push(endpoint); return endpoint;
    }, ...config});
  t.after(() => api.dispose());
  return {api, data, endpoints};
}
const tick = () => new Promise(resolve => setTimeout(resolve, 0));

test('full-content search is an optional capability with no legacy index fallback', () => {
  const bindings = fixtureBindings();
  const renderer = createNativeWorkspaceRenderer(bindings, payload());
  assert.deepEqual(renderer.analysisFormats, ['search']);
  assert.ok(Object.isFrozen(renderer.analysisFormats));
  for (const replacement of [undefined, source => bindings.searchIndexFull(source)]) {
    const old = createNativeWorkspaceRenderer({...bindings, searchIndexFull: replacement}, payload());
    assert.deepEqual(old.analysisFormats, []);
    assert.throws(() => old.analyze('search', 'content'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
    assert.match(old.html('still usable'), /preview/);
  }
});

test('renderer forwards exact source and selected grammar and preserves preview diagnostics', () => {
  const source = '\ufeff# 中𝄞\r\n\r\nconst a = 1;\r\n';
  for (const profile of [undefined, 'commonmark-gfm', 'gfm-plus']) {
    const bindings = fixtureBindings(), renderer = createNativeWorkspaceRenderer(bindings, payload(profile));
    const before = renderer.diagnostics;
    const json = renderer.analyze('search', source), report = JSON.parse(json);
    assert.equal(json, bindings.searchIndexFull(source, profile));
    assert.equal(report.entries[0].text, source);
    assert.equal(report.profile, profile);
    assert.equal(report.fullContent, true);
    assert.equal(renderer.diagnostics, before);
  }
});

test('renderer rejects partial, wrong-profile and incompatible search output explicitly', () => {
  const renderer = createNativeWorkspaceRenderer(fixtureBindings(), payload('gfm-plus'));
  for (const source of ['bad-schema', 'partial', 'wrong-profile']) {
    assert.throws(() => renderer.analyze('search', source), {code: 'UNSUPPORTED_WASM_PACKAGE'});
  }
  for (const source of ['invalid-json', 'invalid-unicode', 'oversized', 'non-string']) {
    assert.throws(() => renderer.analyze('search', source));
  }
  assert.throws(() => renderer.analyze('search', '\ud800'), /Invalid Unicode in search source/);
  assert.throws(() => renderer.analyze('search', '中'.repeat(4 * 1024 * 1024 / 3 + 1)), /search source/);
});

test('real worker returns exact full-content bytes, profile receipts and additive native fields', async t => {
  for (const profile of [undefined, 'commonmark-gfm', 'gfm-plus']) {
    const {api, data} = client(t, payload(profile));
    const source = '\ufeff# Exact 中𝄞\r\n';
    const result = await api.analyzeDocument('search', source, data);
    assert.equal(result.kind, 'search'); assert.equal(result.mimeType, 'application/json');
    assert.equal(result.profile, profile); assert.equal(result.fullContent, true);
    assert.equal(result.bytes.byteOffset, 0);
    assert.equal(result.bytes.byteLength, result.bytes.buffer.byteLength);
    assert.equal(new TextDecoder().decode(result.bytes), fixtureBindings().searchIndexFull(source, profile));
    assert.deepEqual(result.report, JSON.parse(new TextDecoder().decode(result.bytes)));
    assert.deepEqual(result.report.additive_field, {retained: true});
    result.bytes.fill(0);
    assert.equal(api.pendingOperations, 0);
    assert.equal((await api.analyzeDocument('search', 'next', data)).report.entries[0].text, 'next');
  }
});

test('worker captures source and grammar before cold startup and rejects competing operations', async t => {
  const {api, data} = client(t, payload('gfm-plus'));
  const result = api.analyzeDocument('search', 'captured', data);
  data.options.profile = 'commonmark-gfm';
  await assert.rejects(api.analyzeDocument('search', 'second', data), {code: 'ANALYSIS_BUSY'});
  await assert.rejects(api.exportDocument('pdf', 'second', data), {code: 'EXPORT_BUSY'});
  assert.equal((await result).report.profile, 'gfm-plus');
  const next = await api.analyzeDocument('search', 'new', data);
  assert.equal(next.report.profile, 'commonmark-gfm');
  assert.equal(next.report.entries[0].text, 'new');
});

test('invalid and oversized search source is refused before worker creation', async t => {
  const {api, data, endpoints} = client(t);
  await assert.rejects(api.analyzeDocument('search', '\ud800', data), {code: 'ANALYSIS_UNICODE'});
  await assert.rejects(api.analyzeDocument('search', 'a'.repeat(4 * 1024 * 1024 + 1), data), {code: 'ANALYSIS_LIMIT'});
  await assert.rejects(api.analyzeDocument('search', '中'.repeat(4 * 1024 * 1024 / 3 + 1), data), {code: 'ANALYSIS_LIMIT'});
  assert.equal(endpoints.length, 0);
});

test('real worker rejects malformed native entries without poisoning the next explicit request', async t => {
  const {api, data} = client(t);
  for (const source of ['bad-kind', 'bad-anchor', 'bad-text', 'bad-level', 'extra-level', 'missing-entries',
    'too-many', 'invalid-json', 'invalid-unicode', 'oversized', 'non-string']) {
    await assert.rejects(api.analyzeDocument('search', source, data), {code: 'ANALYSIS_RENDER_FAILED'}, source);
    assert.equal(api.closed, false);
    assert.equal((await api.analyzeDocument('search', 'retry', data)).report.fullContent, true);
  }
  for (const source of ['bad-schema', 'partial', 'wrong-profile']) {
    await assert.rejects(api.analyzeDocument('search', source, data), {code: 'UNSUPPORTED_WASM_PACKAGE'}, source);
  }
});

function endpoint(reply) {
  return new class extends EventTarget {
    postMessage(request) {
      queueMicrotask(() => this.dispatchEvent(new MessageEvent('message', {data: request.type === 'init'
        ? {type: 'ready'} : {type: 'result', id: request.id, ...reply(request)}})));
    }
    terminate() { this.stopped = true; }
  }();
}
test('host independently rejects forged coverage, grammar, kind, schema and borrowed byte buffers', async t => {
  const bytes = new TextEncoder().encode(fixtureBindings().searchIndexFull('source', 'gfm-plus'));
  const borrowed = new Uint8Array(bytes.length + 1); borrowed.set(bytes, 1);
  for (const patch of [{kind: 'stats'}, {profile: 'commonmark-gfm'}, {fullContent: undefined},
    {mimeType: 'text/html'}, {bytes: borrowed.subarray(1)}, {bytes: new Uint8Array([255])},
    {bytes: new TextEncoder().encode('{}')}, {bytes: new Uint8Array(new SharedArrayBuffer(8))},
    {bytes: new Uint8Array(8 * 1024 * 1024 + 1)}]) {
    const worker = endpoint(() => ({kind: 'search', mimeType: 'application/json',
      fullContent: true, profile: 'gfm-plus', bytes, ...patch}));
    const {api, data} = client(t, payload('gfm-plus'), {workerFactory: () => worker});
    await assert.rejects(api.analyzeDocument('search', 'source', data), {code: 'ANALYSIS_PROTOCOL'});
    assert.equal(api.closed, true); assert.equal(worker.stopped, true);
  }
});

test('cancellation terminates a blocked search worker and late replies cannot republish it', async t => {
  const latch = new Int32Array(new SharedArrayBuffer(8));
  const {api, data, endpoints} = client(t, payload(), {}, latch.buffer);
  const cancelled = assert.rejects(api.analyzeDocument('search', 'block', data), {code: 'ANALYSIS_CANCELLED'});
  const deadline = Date.now() + 10000;
  while (Atomics.load(latch, 0) !== 1 && Date.now() < deadline) await tick();
  assert.equal(Atomics.load(latch, 0), 1, 'native fixture is synchronously blocked');
  api.invalidate(); await cancelled;
  assert.equal(endpoints[0].stopped, true); assert.equal(api.closed, true);
  await assert.rejects(api.analyzeDocument('search', 'retry', data), {code: 'ANALYSIS_CLOSED'});
});

async function boot(t, createWorker, data = payload()) {
  const globals = {document: globalThis.document, window: globalThis.window};
  const create = URL.createObjectURL, revoke = URL.revokeObjectURL;
  const node = {textContent: JSON.stringify(data)};
  globalThis.document = {querySelector: () => node}; globalThis.window = new EventTarget();
  URL.createObjectURL = () => 'data:text/javascript;base64,' + Buffer.from(data.bindings).toString('base64');
  URL.revokeObjectURL = () => {};
  t.after(() => {
    URL.createObjectURL = create; URL.revokeObjectURL = revoke;
    for (const [key, value] of Object.entries(globals)) {
      if (value === undefined) delete globalThis[key]; else globalThis[key] = value;
    }
  });
  bootNativeWorkspace(createNativeWorkspaceRenderer, createWorker);
  const engine = window.__fmdNativeRuntime;
  assert.equal(await engine.ready, true);
  return {engine, node};
}

test('workspace boot discards stale search replies and a replacement worker owns the next operation', async t => {
  const jobs = []; let starts = 0, stops = 0;
  const {engine, node} = await boot(t, () => {
    starts++;
    let reject;
    return {analyzeDocument(kind, markdown, state) {
      return new Promise((resolve, no) => { reject = no; jobs.push({kind, markdown, state, resolve}); });
    }, dispose() { stops++; reject?.(new Error('disposed')); }};
  });
  assert.deepEqual(engine.analysisFormats, ['search']);
  const saved = node.textContent;
  let source = 'same';
  const first = assert.rejects(engine.analyzeDocument('search', source, () => source === 'same'), {code: 'ANALYSIS_CANCELLED'});
  await tick(); source = 'edit'; jobs[0].resolve({kind: 'search'}); await first;
  assert.equal(stops, 1); assert.equal(engine.analysisPending, false);
  const second = engine.analyzeDocument('search', source);
  await tick(); jobs[1].resolve({kind: 'search', marker: 'new'});
  assert.equal((await second).marker, 'new'); assert.equal(starts, 2);
  assert.equal(node.textContent, saved);
  const hidden = assert.rejects(engine.analyzeDocument('search', source), {code: 'ANALYSIS_CANCELLED'});
  await tick(); window.dispatchEvent(new Event('pagehide')); await hidden;
  jobs[2].resolve({kind: 'search', marker: 'stale'});
  assert.throws(() => engine.analyzeDocument('search', source), {code: 'ANALYSIS_SUSPENDED'});
  window.dispatchEvent(new Event('pageshow'));
  const resumed = engine.analyzeDocument('search', 'resumed');
  await tick(); jobs[3].resolve({kind: 'search', marker: 'resumed'});
  assert.equal((await resumed).marker, 'resumed'); assert.equal(starts, 4);
  assert.equal(node.textContent, saved);
});

test('older native packages reject search before creating any worker', async t => {
  const data = payload(undefined, bindingsSource.replace('searchIndexFull, searchIndex,', 'noSearch, searchIndex,'));
  const {engine} = await boot(t, () => assert.fail('unsupported search must not start a worker'), data);
  assert.deepEqual(engine.analysisFormats, []);
  assert.throws(() => engine.analyzeDocument('search', 'source'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
});
