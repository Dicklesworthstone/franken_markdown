import assert from 'node:assert/strict';
import test from 'node:test';
import {Worker, isMainThread, parentPort, workerData} from 'node:worker_threads';
import {createWorkerRenderer, installDocumentWorker, DOCUMENT_SOURCE_LIMIT,
  SEARCH_INDEX_REPORT_LIMIT} from './document_worker.mjs';
import {WORKER_PROTOCOL} from './worker_transport.mjs';

// Explicit renderer double, not a Markdown parser. Actual worker threads run
// production admission, RPC, native-receipt validation and output ownership.
const utf8 = value => new TextEncoder().encode(value);
function report(source, options = {}, calls = 1) {
  return {schema: 'fmd-search-index-v1',
    ...(options.profile === undefined ? {} : {profile: options.profile}),
    ...(options.fullContent === true ? {fullContent: true} : {}),
    entries: [{kind: 'heading', level: 2, anchor: 'section-中', text: 'Heading Ω'},
      {kind: 'paragraph', anchor: 'fn-detail', text: 'Native body 😀'}],
    fixture: {source, options: {...options}, calls}, extension: {preserved: true}};
}
function renderer(mode = '') {
  let calls = 0;
  const api = {
    searchIndex(source, options) {
      if (source === 'block') {
        parentPort.postMessage({fixture: 'blocked'});
        Atomics.wait(new Int32Array(workerData.latch), 0, 0);
      }
      if (mode === 'throws') throw Error('native fixture failure');
      const value = report(source, options, ++calls);
      if (mode === 'missing-full') delete value.fullContent;
      if (mode === 'stale-full') value.fullContent = false;
      if (mode === 'unsolicited-full') value.fullContent = true;
      if (mode === 'missing-profile') delete value.profile;
      if (mode === 'stale-profile') value.profile = 'gfm-plus';
      if (mode === 'inherited-full') {
        delete value.fullContent; Object.setPrototypeOf(value, {fullContent: true});
      }
      if (mode === 'accessor-full') Object.defineProperty(value, 'fullContent', {
        get() {throw Error('receipt accessor must not execute');}, enumerable: true});
      if (mode === 'inherited-profile') {
        delete value.profile; Object.setPrototypeOf(value, {profile: options.profile});
      }
      if (mode === 'accessor-profile') Object.defineProperty(value, 'profile', {
        get() {throw Error('receipt accessor must not execute');}, enumerable: true});
      if (mode === 'schema') value.schema = 'other-schema';
      if (mode === 'entries') value.entries = {};
      if (mode === 'sparse') value.entries = Array(1);
      if (mode === 'entry-accessor') Object.defineProperty(value.entries, '0', {
        get() {throw Error('entry accessor must not execute');}});
      if (mode === 'kind') value.entries[0].kind = 'table';
      if (mode === 'level') value.entries[0].level = 7;
      if (mode === 'paragraph-level') value.entries[1].level = 2;
      if (mode === 'anchor') value.entries[0].anchor = null;
      if (mode === 'text') value.entries[0].text = 1;
      if (mode === 'oversized') value.padding = 'x'.repeat(SEARCH_INDEX_REPORT_LIMIT);
      return value;
    },
    renderHtml(source) {
      return {format: 'html', mimeType: 'text/html; charset=utf-8', extension: 'html',
        sourceLength: utf8(source).length, bytes: utf8('<html><head></head><body>fixture</body></html>'),
        diagnostics: []};
    },
  };
  if (mode === 'missing') delete api.searchIndex;
  return api;
}

class Endpoint extends EventTarget {
  constructor(mode = '') {
    super();
    this.stopped = false;
    this.latch = new SharedArrayBuffer(4);
    this.blocked = new Promise((resolve, reject) => {
      this.onBlocked = resolve; this.onUnblockedExit = reject;
    });
    // Most tests never block; cleanup must not create an unhandled rejection.
    this.blocked.catch(() => {});
    this.worker = new Worker(new URL(import.meta.url), {workerData: {mode, latch: this.latch}});
    this.exited = new Promise(resolve => this.worker.once('exit', code => {
      if (!this.didBlock) this.onUnblockedExit(Error('worker exited before the blocking fixture ran'));
      resolve(code);
    }));
    this.worker.on('message', data => {
      if (data.fixture === 'blocked') {this.didBlock = true; this.onBlocked();}
      else this.dispatchEvent(new MessageEvent('message', {data}));
    });
    this.worker.on('error', () => this.dispatchEvent(new Event('error')));
    this.worker.on('messageerror', () => this.dispatchEvent(new Event('messageerror')));
  }
  postMessage(data, transfer) {this.worker.postMessage(data, transfer);}
  release() {Atomics.store(new Int32Array(this.latch), 0, 1); Atomics.notify(new Int32Array(this.latch), 0);}
  terminate() {this.stopped = true; return this.worker.terminate();}
}
function client(t, mode = '', options = {}) {
  const endpoints = [];
  const api = createWorkerRenderer({timeoutMs: 10000, workerFactory() {
    const endpoint = new Endpoint(mode); endpoints.push(endpoint); return endpoint;
  }, ...options});
  t.after(async () => {api.dispose(); await Promise.all(endpoints.map(endpoint => endpoint.exited));});
  return {api, endpoints};
}
function envelope(source, options = {}) {
  const value = report(source, options);
  return {format: 'search-index', sourceLength: utf8(source).length,
    ...(options.profile === undefined ? {} : {profile: options.profile}),
    ...(options.fullContent === true ? {fullContent: true} : {}), json: utf8(JSON.stringify(value))};
}
function synthetic(t, mutate, options = {}) {
  const endpoint = new class extends EventTarget {
    postMessage(request) {
      const value = envelope(request.args[1], request.args[2]);
      mutate(value);
      queueMicrotask(() => this.dispatchEvent(new MessageEvent('message', {data: {
        protocol: WORKER_PROTOCOL, id: request.id, ok: true, state: null, value,
      }})));
    }
    terminate() {this.stopped = true;}
  }();
  return {...client(t, '', {...options, workerFactory: () => endpoint}), endpoint};
}

if (!isMainThread) {
  const listeners = new Map();
  installDocumentWorker({
    addEventListener(_kind, listener) {
      const wrapped = data => listener({data}); listeners.set(listener, wrapped); parentPort.on('message', wrapped);
    },
    removeEventListener(_kind, listener) {parentPort.off('message', listeners.get(listener));},
    postMessage(data, transfer) {parentPort.postMessage(data, transfer);},
  }, async () => renderer(workerData.mode));
} else {
  test('search is lazy and captures exact source, coverage and dialect before dispatch', async t => {
    const {api, endpoints} = client(t);
    assert.equal(endpoints.length, 0);
    let source = '\ufeff# 日本語 😀\r\n[body](#fn-detail)\r';
    const original = source, options = {fullContent: true, profile: 'commonmark-gfm'};
    const pending = api.searchIndex(source, options);
    source = 'replaced'; options.profile = 'gfm-plus'; options.fullContent = false;
    const result = await pending;
    assert.equal(result.schema, 'fmd-search-index-v1');
    assert.equal(result.fullContent, true); assert.equal(result.profile, 'commonmark-gfm');
    assert.equal(result.fixture.source, original);
    assert.deepEqual(result.fixture.options, {fullContent: true, profile: 'commonmark-gfm'});
    assert.deepEqual(result.entries, report(original).entries);
    assert.deepEqual(result.extension, {preserved: true});
    assert.ok(Object.isFrozen(result));
    result.entries[0].text = 'consumer edit';
    const again = await api.searchIndex('second', {fullContent: true});
    assert.equal(again.entries[0].text, 'Heading Ω'); assert.equal(again.fixture.calls, 2);
    assert.equal((await api.renderHtml('# still reusable')).format, 'html');
    assert.equal(endpoints.length, 1);
    assert.equal(api.pendingOperations, 0); assert.equal(api.pendingBytes, 0);
  });

  test('omission, false and undefined retain legacy search without a full-content receipt', async t => {
    const {api} = client(t);
    for (const options of [undefined, {}, {fullContent: false}, {fullContent: undefined},
      {profile: undefined, fullContent: false}]) {
      const result = await api.searchIndex('legacy', options);
      assert.equal(Object.hasOwn(result, 'fullContent'), false);
      assert.equal(Object.hasOwn(result, 'profile'), false);
      assert.deepEqual(result.fixture.options, {});
    }
  });

  test('both canonical profiles survive legacy and full-content worker publication', async t => {
    const {api} = client(t);
    for (const profile of ['commonmark-gfm', 'gfm-plus']) for (const fullContent of [false, true]) {
      const value = await api.searchIndex('source', {profile, fullContent});
      assert.equal(value.profile, profile);
      assert.equal(value.fixture.options.profile, profile);
      assert.equal(value.fullContent, fullContent ? true : undefined);
      assert.equal(Object.hasOwn(value, 'fullContent'), fullContent);
    }
  });

  test('invalid sources, data options, early abort and ingress budget reject before worker creation', async t => {
    const {api, endpoints} = client(t);
    for (const source of [null, {}, '\ud800', '\udc00', 'x'.repeat(DOCUMENT_SOURCE_LIMIT + 1),
      '中'.repeat(Math.floor(DOCUMENT_SOURCE_LIMIT / 3) + 1)])
      await assert.rejects(api.searchIndex(source));
    for (const options of [null, [], {fullContent: 1}, {fullContent: 'true'}, {fullContent: null},
      {profile: null}, {profile: 'gfm'}, {font: 'serif'}, {[Symbol('field')]: true},
      Object.create({fullContent: true}), {get profile() {assert.fail('profile accessor invoked');}},
      {get fullContent() {assert.fail('coverage accessor invoked');}},
      {fullContent: {valueOf() {assert.fail('coverage coercion');}}}])
      await assert.rejects(api.searchIndex('source', options), {code: 'INVALID_OPTIONS'});
    const stop = new AbortController(); stop.abort();
    await assert.rejects(api.searchIndex('source', {}, {signal: stop.signal}), {code: 'ABORTED'});
    await assert.rejects(api.render('search', 'source'), {code: 'INVALID_OPTIONS'});
    assert.equal(endpoints.length, 0); assert.equal(api.pendingBytes, 0);
    const limited = client(t, '', {maxPendingBytes: 1024});
    await assert.rejects(limited.api.searchIndex('x'.repeat(200)), {code: 'WORKER_QUEUE_FULL'});
    assert.equal(limited.endpoints.length, 0);
    assert.equal((await limited.api.searchIndex('small')).fixture.source, 'small');
  });

  test('first request owns its option absence before a reentrant worker factory mutates the caller', async t => {
    const options = {}, endpoints = [];
    const {api} = client(t, '', {workerFactory() {
      options.fullContent = true; options.profile = 'gfm-plus';
      const endpoint = new Endpoint(); endpoints.push(endpoint); return endpoint;
    }});
    t.after(async () => {api.dispose(); await Promise.all(endpoints.map(endpoint => endpoint.exited));});
    const value = await api.searchIndex('captured', options);
    assert.equal(Object.hasOwn(value, 'fullContent'), false);
    assert.equal(Object.hasOwn(value, 'profile'), false);
    assert.deepEqual(value.fixture.options, {});
  });

  test('queued requests capture coverage, dialect and source; queued abort leaves active native work alive', async t => {
    const {api, endpoints} = client(t);
    const active = api.searchIndex('block', {fullContent: true});
    await endpoints[0].blocked;
    const stop = new AbortController();
    const cancelled = assert.rejects(api.searchIndex('cancelled', {}, {signal: stop.signal}), {code: 'ABORTED'});
    const absent = {}, explicit = {fullContent: true, profile: 'commonmark-gfm'};
    let source = '\ufeffqueued 中\r\n';
    const original = source, legacy = api.searchIndex('legacy queued', absent);
    const kept = api.searchIndex(source, explicit);
    source = 'changed'; absent.fullContent = true; absent.profile = 'gfm-plus';
    explicit.fullContent = false; explicit.profile = 'gfm-plus';
    stop.abort(); await cancelled;
    assert.equal(api.disposed, false); assert.equal(endpoints[0].stopped, false);
    endpoints[0].release();
    const [first, old, full] = await Promise.all([active, legacy, kept]);
    assert.equal(first.fixture.source, 'block');
    assert.equal(Object.hasOwn(old, 'fullContent'), false); assert.equal(Object.hasOwn(old, 'profile'), false);
    assert.equal(full.fixture.source, original); assert.equal(full.fullContent, true);
    assert.equal(full.profile, 'commonmark-gfm');
    assert.equal(full.fixture.calls, 3);
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });

  test('active abort terminates synchronous indexing and loses queued work without replay', async t => {
    const {api, endpoints} = client(t), stop = new AbortController();
    const active = assert.rejects(api.searchIndex('block', {fullContent: true}, {signal: stop.signal}), {code: 'ABORTED'});
    const queued = assert.rejects(api.renderHtml('queued'), {code: 'SESSION_LOST'});
    await endpoints[0].blocked; stop.abort();
    await Promise.all([active, queued]);
    assert.equal(endpoints[0].stopped, true); assert.equal(api.disposed, true);
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
    await assert.rejects(api.searchIndex('never replay'), {code: 'SESSION_DISPOSED'});
    assert.equal(endpoints.length, 1);
  });

  test('active search deadline terminates a warmed worker blocked inside native indexing', async t => {
    const {api, endpoints} = client(t);
    await api.searchIndex('warm worker before measuring the deadline');
    const expired = assert.rejects(api.searchIndex('block', {}, {timeoutMs: 200}), {code: 'TIMEOUT'});
    await endpoints[0].blocked; await expired;
    assert.equal(api.disposed, true); assert.equal(endpoints[0].stopped, true);
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });

  test('queued deadline releases only its own reservation while native indexing is active', async t => {
    const {api, endpoints} = client(t);
    const active = api.searchIndex('block');
    await endpoints[0].blocked;
    await assert.rejects(api.searchIndex('timed out in queue', {}, {timeoutMs: 20}), {code: 'TIMEOUT'});
    assert.equal(api.disposed, false); assert.equal(endpoints[0].stopped, false);
    assert.equal(api.pendingOperations, 1);
    endpoints[0].release(); await active;
    const next = await api.searchIndex('still usable');
    assert.equal(next.fixture.calls, 2);
    assert.equal(api.pendingBytes, 0);
  });

  test('missing and stale native capability receipts fail closed and lose queued publication', async t => {
    for (const mode of ['missing', 'missing-full', 'stale-full', 'missing-profile', 'stale-profile',
      'inherited-full', 'accessor-full', 'inherited-profile', 'accessor-profile']) {
      const {api} = client(t, mode);
      const active = assert.rejects(api.searchIndex('source', {fullContent: true, profile: 'commonmark-gfm'}),
        {code: 'UNSUPPORTED_WASM_PACKAGE'}, mode);
      const queued = assert.rejects(api.renderHtml('queued'), {code: 'SESSION_LOST'});
      await Promise.all([active, queued]);
      assert.equal(api.disposed, true, mode); assert.equal(api.pendingBytes, 0, mode);
    }
    const {api} = client(t, 'unsolicited-full');
    await assert.rejects(api.searchIndex('legacy', {fullContent: false}), {code: 'UNSUPPORTED_WASM_PACKAGE'});
    assert.equal(api.disposed, true);
  });

  test('invalid native schema and entries are refused before a navigable search report is published', async t => {
    for (const mode of ['schema', 'entries', 'sparse', 'entry-accessor', 'kind', 'level',
      'paragraph-level', 'anchor', 'text', 'throws']) {
      const {api} = client(t, mode);
      const active = assert.rejects(api.searchIndex('source'),
        {code: mode === 'throws' ? 'RENDER_FAILED' : 'WORKER_PROTOCOL_ERROR'}, mode);
      const queued = assert.rejects(api.renderHtml('queued'), {code: 'SESSION_LOST'});
      await Promise.all([active, queued]);
      assert.equal(api.disposed, true, mode); assert.equal(api.pendingBytes, 0, mode);
    }
  });

  test('UTF-8 report bytes obey the exact output boundary and the independent eight-MiB ceiling', async t => {
    const source = '中😀', options = {fullContent: true, profile: 'commonmark-gfm'};
    const base = await client(t).api.searchIndex(source, options);
    const serialized = JSON.stringify(base), size = Buffer.byteLength(serialized);
    assert.ok(size > serialized.length);
    const exact = await client(t, '', {maxOutputBytes: size}).api.searchIndex(source, options);
    assert.deepEqual(exact, base);
    const small = client(t, '', {maxOutputBytes: size - 1});
    await assert.rejects(small.api.searchIndex(source, options), {code: 'BUDGET_EXCEEDED'});
    assert.equal(small.api.disposed, true); assert.equal(small.api.pendingBytes, 0);
    const large = client(t, 'oversized', {maxOutputBytes: SEARCH_INDEX_REPORT_LIMIT * 2});
    await assert.rejects(large.api.searchIndex('source'), {code: 'BUDGET_EXCEEDED'});
    assert.equal(large.api.disposed, true);
  });

  test('host verifies captured source length, coverage and profile in both envelope and JSON', async t => {
    const jsonChange = change => value => {
      const decoded = JSON.parse(new TextDecoder().decode(value.json)); change(decoded);
      value.json = utf8(JSON.stringify(decoded));
    };
    for (const corrupt of [
      value => {value.sourceLength++;}, value => {delete value.fullContent;},
      value => {value.fullContent = false;}, value => {delete value.profile;},
      value => {value.profile = 'gfm-plus';},
      jsonChange(value => {delete value.fullContent;}),
      jsonChange(value => {value.fullContent = false;}),
      jsonChange(value => {delete value.profile;}),
      jsonChange(value => {value.profile = 'gfm-plus';}),
    ]) {
      const {api, endpoint} = synthetic(t, corrupt);
      await assert.rejects(api.searchIndex('中😀', {fullContent: true, profile: 'commonmark-gfm'}), {code: 'WORKER_PROTOCOL_ERROR'});
      assert.equal(api.disposed, true); assert.equal(endpoint.stopped, true);
      assert.equal(api.pendingBytes, 0);
    }
    for (const corrupt of [value => {value.fullContent = true;},
      jsonChange(value => {value.fullContent = true;})]) {
      const {api} = synthetic(t, corrupt);
      await assert.rejects(api.searchIndex('legacy', {fullContent: false}), {code: 'WORKER_PROTOCOL_ERROR'});
    }
  });

  test('host independently rejects malformed JSON, UTF-8, schema, entries and non-owned buffers', async t => {
    for (const corrupt of [
      value => {value.format = 'html';}, value => {value.sourceLength = -1;},
      value => {value.json = new Uint8Array([0xc3, 0x28]);},
      value => {value.json = utf8('{');}, value => {value.json = utf8('{}');},
      value => {value.json = utf8(JSON.stringify({schema: 'fmd-search-index-v1', entries: [{kind: 'heading', level: 0, anchor: 'x', text: 'x'}]}));},
      value => {value.json = utf8(JSON.stringify({schema: 'fmd-search-index-v1', entries: [{kind: 'paragraph', level: 2, anchor: 'x', text: 'x'}]}));},
      value => {value.json = new Uint8Array(new SharedArrayBuffer(8));},
      value => {const buffer = new Uint8Array(value.json.length + 1); buffer.set(value.json, 1); value.json = buffer.subarray(1);},
      value => {value.json = new Uint8Array(0);}, value => {value.json = value.json.buffer;},
    ]) {
      const {api, endpoint} = synthetic(t, corrupt);
      await assert.rejects(api.searchIndex('source'), {code: 'WORKER_PROTOCOL_ERROR'});
      assert.equal(api.disposed, true); assert.equal(endpoint.stopped, true);
    }
  });

  test('host receipt accessors are refused without evaluating them', async t => {
    for (const field of ['profile', 'fullContent']) {
      let read = false;
      const {api, endpoint} = synthetic(t, value => Object.defineProperty(value, field, {
        get() {read = true; throw Error('untrusted getter');}, enumerable: true,
      }));
      await assert.rejects(api.searchIndex('source', {profile: 'commonmark-gfm', fullContent: true}), {code: 'WORKER_PROTOCOL_ERROR'});
      assert.equal(read, false); assert.equal(endpoint.stopped, true);
    }
  });

  test('worker-factory reentry and disposal cannot dispatch or retain search requests', async t => {
    let api, nested, posts = 0, terminated = false;
    api = createWorkerRenderer({workerFactory() {
      nested = assert.rejects(api.searchIndex('nested'), {code: 'WORKER_STARTING'});
      api.dispose();
      return {terminate() {terminated = true;}, postMessage() {posts++;}, addEventListener() {}, removeEventListener() {}};
    }});
    t.after(() => api.dispose());
    await assert.rejects(api.searchIndex('outer'), {code: 'SESSION_DISPOSED'}); await nested;
    assert.equal(posts, 0); assert.equal(terminated, true);
    assert.equal(api.pendingBytes, 0); assert.equal(api.pendingOperations, 0);
  });
}
