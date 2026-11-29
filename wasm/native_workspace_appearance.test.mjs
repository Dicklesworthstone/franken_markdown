// Production saved factories, persistence and worker transport. Native bindings
// are explicit ABI doubles; these tests do not assert rendered Rust pixels.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import vm from 'node:vm';
import {Worker} from 'node:worker_threads';
import {createNativeWorkspaceRenderer} from './interactive_runtime.mjs';
import {createWorkspacePreviewWorker} from './interactive_preview.mjs';
import {createWorkspaceExporterWithLoader, createNativeSourceProject, readNativeSourceProject} from './interactive_export.mjs';
import {createNativeSourceProjectCodec} from './native_source_project.mjs';

const palettes = ['auto', 'light', 'dark', 'charcoal', 'high-contrast-light', 'high-contrast-dark'];
const source = '\ufeff# Palette café 😀\r\n\r\nOriginal text\r';
const geometry = [792, 612, 24, 36, 48, 60];
const utf8 = new TextEncoder();
function fixture() {
  const calls = [], bindings = {};
  const routes = [
    ['renderHtmlConfiguredAdvanced', 21, 'text/html'],
    ['renderPdfConfiguredMulti', 28, 'application/pdf'],
    ['renderEpubConfiguredAdvanced', 19, 'application/epub+zip'],
    ['renderSvgConfiguredResources', 14, 'image/svg+xml'],
    ['renderHtmlConfiguredAppearance', 24, 'text/html'],
    ['renderPdfConfiguredAppearance', 41, 'application/pdf'],
    ['renderEpubConfiguredAppearance', 22, 'application/epub+zip'],
    ['renderSvgConfiguredAppearance', 18, 'image/svg+xml'],
  ];
  for (const [name, count, mimeType] of routes) {
    const render = (...args) => {
      calls.push({name, args});
      const json = JSON.stringify({name, args}, (_, value) => ArrayBuffer.isView(value) ? [...value] : value);
      const text = mimeType === 'text/html'
        ? '<html><head><style>@media (prefers-color-scheme: dark){body{color:white}}</style></head><body>' + json + '</body></html>'
        : mimeType === 'application/pdf' ? '%PDF-ADAPTER\n' + json
        : mimeType === 'application/epub+zip' ? 'PK\u0003\u0004' + json : '<svg><desc>' + json + '</desc></svg>';
      const bytes = new TextEncoder().encode(text);
      return {mimeType, bytes, diagnosticsJson: () => '[]', free() {bytes.fill(0);}};
    };
    Object.defineProperty(render, 'length', {value: count, configurable: true}); bindings[name] = render;
  }
  for (const [name, count] of [['verifyPdfConfigured', 38], ['verifyPdfConfiguredAppearance', 39]]) {
    const verify = (...args) => {
      calls.push({name, args});
      return JSON.stringify({schema_version: '1', target: 'pdf', verdict: 'clean', page_count: 0,
        digest: 'fnv1a64:0123456789abcdef', pages: [], findings: [], anchors: {resolved: 0, unresolved: []},
        adapter_request: {name, args}, extension: 'retained'});
    };
    Object.defineProperty(verify, 'length', {value: count, configurable: true}); bindings[name] = verify;
  }
  bindings.renderInteractiveHtmlConfigured = markdown => ({mimeType: 'text/html',
    bytes: new TextEncoder().encode('<html><head></head><body><div class="fmd-content" id="fmd-content"></div>\n  </main>\n</div>\n'
      + '<script type="application/json" id="fmd-raw-source">' + JSON.stringify(markdown).replace(/</g, '\\u003c')
      + '</script>\n<script>\nwindow.__fmdNativeRuntime; /* fmd-async-preview-v1 */\n</script></body></html>'),
    diagnosticsJson: () => '[]', free() {}});
  return {calls, bindings};
}
function payload(options = {}) {
  return {version: 1, options: {font: 'serif', darkMode: 'disabled', fontScale: 1.25, ...options},
    images: [{destination: 'logo.png', bytes: 'AQID'}],
    fonts: [{slot: 'body-regular', bytes: 'BAUG', weight: 555}]};
}
const unsupported = {code: 'UNSUPPORTED_WASM_PACKAGE'};
const plain = value => JSON.parse(JSON.stringify(value));

for (const appearance of palettes) test(`saved workspace ${appearance} reaches all publication and verification bindings`, () => {
  const f = fixture(), data = payload({appearance, profile: 'commonmark-gfm', author: 'Author', title: 'Title',
    lang: 'fr', pageGeometry: geometry, running: {header: {center: '{title}', image: {dest: 'logo.png'}}},
    typography: {lineHeight: 1.6}, toc: true, tocDepth: 4, baselineGridPt: 12, pdfA: '2b', pdfAStrict: true});
  const renderer = createNativeWorkspaceRenderer(f.bindings, data);
  assert.deepEqual(renderer.exportFormats, ['html', 'pdf', 'epub', 'svg']);
  assert.ok(renderer.analysisFormats.includes('layout'));
  const html = renderer.html(source, {theme: 'dark', scale: 1.2});
  let call = f.calls.at(-1);
  assert.equal(call.name, 'renderHtmlConfiguredAppearance'); assert.equal(call.args.length, 24);
  assert.deepEqual(call.args.slice(19), [undefined, undefined, 'commonmark-gfm', 'Author', appearance]);
  assert.equal(call.args[6], 1.5); assert.equal(call.args[0], source);
  assert.deepEqual([...call.args[7]], [4, 5, 6]); assert.deepEqual([...call.args[14]], [1, 2, 3]);
  assert.match(html, /Content-Security-Policy/);
  if (appearance === 'auto') assert.match(html, /@media all/);
  else assert.match(html, /@media \(prefers-color-scheme: dark\)/);
  renderer.pdf(source); call = f.calls.at(-1);
  assert.equal(call.name, 'renderPdfConfiguredAppearance'); assert.equal(call.args.length, 41);
  assert.deepEqual([...call.args[27]], geometry); assert.equal(call.args[28][1], '{title}');
  assert.equal(call.args[32][0], 'logo.png'); assert.equal(call.args[35], 'theme-spacing,line-height=1.6');
  assert.deepEqual(call.args.slice(36), ['2b', true, 12, 'commonmark-gfm', appearance]);
  assert.equal(call.args[21], 1.25);
  renderer.epub(source); call = f.calls.at(-1);
  assert.equal(call.name, 'renderEpubConfiguredAppearance'); assert.equal(call.args.length, 22);
  assert.deepEqual(call.args.slice(18), [undefined, 'commonmark-gfm', 'Author', appearance]);
  renderer.svg(source); call = f.calls.at(-1);
  assert.equal(call.name, 'renderSvgConfiguredAppearance'); assert.equal(call.args.length, 18);
  assert.deepEqual(call.args.slice(14), ['commonmark-gfm', true, 4, appearance]);
  const report = JSON.parse(renderer.analyze('layout', source)); call = f.calls.at(-1);
  assert.equal(call.name, 'verifyPdfConfiguredAppearance'); assert.equal(call.args.length, 39);
  assert.deepEqual(call.args.slice(36), [12, 'commonmark-gfm', appearance]);
  assert.equal(report.appearance, appearance); assert.equal(report.digest, 'fnv1a64:0123456789abcdef');
  assert.equal(report.extension, 'retained');
});

test('omission and clearing a palette preserve exact legacy calls and resource ownership', () => {
  const f = fixture(), data = payload();
  const renderer = createNativeWorkspaceRenderer(f.bindings, data), images = data.images, fonts = data.fonts;
  renderer.html(source); const htmlBefore = f.calls.at(-1);
  renderer.pdf(source); const pdfBefore = f.calls.at(-1);
  const patch = {appearance: 'charcoal'}, staged = renderer.stageSettings(patch); patch.appearance = 'light';
  staged.html(source); assert.equal(f.calls.at(-1).args.at(-1), 'charcoal');
  assert.equal(renderer.settings.appearance, undefined);
  staged.commit(); assert.equal(renderer.settings.appearance, 'charcoal');
  renderer.pdf(source); assert.equal(f.calls.at(-1).args.at(-1), 'charcoal');
  staged.rollback(); assert.equal(Object.hasOwn(renderer.settings, 'appearance'), false);
  renderer.html(source); assert.deepEqual(f.calls.at(-1), htmlBefore);
  renderer.pdf(source); assert.deepEqual(f.calls.at(-1), pdfBefore);
  renderer.stageSettings({appearance: 'auto'}).commit();
  renderer.stageSettings({appearance: undefined}).commit();
  renderer.pdf(source); assert.deepEqual(f.calls.at(-1), pdfBefore);
  assert.equal(data.images, images); assert.equal(data.fonts, fonts);
});

test('missing or underspecified palette bindings reject before saved resource decoding', () => {
  for (const name of ['renderHtmlConfiguredAppearance', 'renderPdfConfiguredAppearance']) {
    for (const short of [false, true]) {
      const f = fixture();
      if (short) Object.defineProperty(f.bindings[name], 'length', {value: f.bindings[name].length - 1});
      else delete f.bindings[name];
      const data = payload({appearance: 'auto'});
      Object.defineProperty(data, 'images', {get() {assert.fail('resource read before ABI admission');}});
      assert.throws(() => createNativeWorkspaceRenderer(f.bindings, data), unsupported);
      assert.equal(f.calls.length, 0);
      const old = createNativeWorkspaceRenderer(f.bindings, payload());
      assert.throws(() => old.stageSettings({appearance: 'dark'}), unsupported);
      old.html(source); old.pdf(source);
    }
  }
  for (const [name, format, count] of [['renderEpubConfiguredAppearance', 'epub', 22],
    ['renderSvgConfiguredAppearance', 'svg', 18], ['verifyPdfConfiguredAppearance', 'layout', 39]]) {
    for (const short of [false, true]) {
      const f = fixture();
      if (short) Object.defineProperty(f.bindings[name], 'length', {value: count - 1});
      else delete f.bindings[name];
      const renderer = createNativeWorkspaceRenderer(f.bindings, payload({appearance: 'dark'}));
      assert.ok(!(format === 'layout' ? renderer.analysisFormats : renderer.exportFormats).includes(format));
      assert.throws(() => format === 'layout' ? renderer.analyze(format, source) : renderer[format](source), unsupported);
      renderer.html(source); renderer.pdf(source);
    }
  }
});

test('source-project codecs retain palette without granting executable or resource authority', () => {
  const factories = [createNativeSourceProjectCodec, vm.runInNewContext('(' + createNativeSourceProjectCodec.toString() + ')',
    {TextEncoder, TextDecoder, Blob, atob})];
  for (const make of factories) for (const appearance of palettes) {
    const codec = make(), data = payload({appearance, profile: 'gfm-plus', pageGeometry: geometry});
    const project = codec.encode({source, options: data.options, images: data.images, fonts: data.fonts});
    const reopened = codec.decode(project.bytes);
    assert.equal(reopened.source, source); assert.equal(reopened.options.appearance, appearance);
    assert.deepEqual(plain(reopened.images), data.images); assert.deepEqual(plain(reopened.fonts), data.fonts);
    assert.equal(codec.renderOptions(reopened).appearance, appearance);
  }
  const options = {appearance: 'charcoal', get pdfImages() {options.appearance = 'light'; return [];}};
  assert.equal(readNativeSourceProject(createNativeSourceProject(source, options).bytes).options.appearance, 'charcoal');
});

test('invalid and accessor palettes never enter a saved project or renderer', () => {
  const accessor = {get appearance() {assert.fail('appearance getter executed');}};
  for (const options of [accessor, Object.create({appearance: 'dark'}), ...[null, '', 'Dark', false, {}, []]
    .map(appearance => ({appearance}))]) {
    assert.throws(() => createNativeSourceProject(source, options), {code: 'INVALID_OPTIONS'});
    assert.throws(() => createNativeSourceProjectCodec().encode({source, options, images: [], fonts: []}));
    const f = fixture(); assert.throws(() => createNativeWorkspaceRenderer(f.bindings, {...payload(), options}));
    assert.equal(f.calls.length, 0);
  }
});

test('serialized renderer and complete workspace package preserve one applied palette', async () => {
  const factory = vm.runInNewContext('(' + createNativeWorkspaceRenderer.toString() + ')',
    {TextEncoder, TextDecoder, Uint8Array, Uint32Array, Float64Array, atob});
  const f = fixture(), data = payload({appearance: 'high-contrast-light'});
  const renderer = factory(f.bindings, data); renderer.html(source); renderer.pdf(source);
  assert.equal(f.calls.at(-1).args.at(-1), 'high-contrast-light');
  const exporter = await createWorkspaceExporterWithLoader({wasm: Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0),
    bindings: 'export default async function(){}'}, async () => f.bindings);
  const output = exporter.renderProject(createNativeSourceProject(source, {appearance: 'charcoal', font: 'serif'}).bytes);
  assert.equal(output.appearance, 'charcoal');
  const saved = JSON.parse(output.text().split('<script type="application/json" id="fmd-native-runtime">')[1].split('</script>')[0]);
  assert.equal(saved.options.appearance, 'charcoal');
  const reopened = factory(f.bindings, saved); reopened.pdf(source);
  assert.equal(f.calls.at(-1).args.at(-1), 'charcoal');
  assert.equal(Object.hasOwn(exporter.render(source), 'appearance'), false);
});

function workerClient(t, options = {}, {tamper, factory = createNativeWorkspaceRenderer} = {}) {
  const data = payload(options);
  const names = Object.keys(fixture().bindings);
  data.wasm = 'AGFzbQEAAAA=';
  data.bindings = 'const fixture = (' + fixture.toString() + ')();\nexport const {' + names.join(',') + '} = fixture.bindings;\n'
    + 'export default async function({module_or_path}) {await WebAssembly.instantiate(module_or_path);}';
  let terminated = false;
  const client = createWorkspacePreviewWorker(factory, data, {timeoutMs: 10000,
    workerFactory(code) {
      const thread = new Worker(`
        const {parentPort, workerData} = require('node:worker_threads');
        globalThis.self = globalThis;
        URL.createObjectURL = () => 'data:text/javascript;base64,' + Buffer.from(workerData).toString('base64');
        URL.revokeObjectURL = () => {};
        globalThis.postMessage = (value, transfer) => parentPort.postMessage(value, transfer);
        ${code}
        parentPort.on('message', data => onmessage({data}));
      `, {eval: true, workerData: data.bindings});
      const listeners = new Map();
      return {
        addEventListener(name, fn) {
          const wrapper = value => {if (name === 'message') {tamper?.(value); fn({data: value});} else fn(value);};
          listeners.set(name, wrapper); thread.on(name, wrapper);
        },
        removeEventListener(name) {
          const wrapper = listeners.get(name);
          if (wrapper) thread.off(name, wrapper);
          listeners.delete(name);
        },
        postMessage(value) {thread.postMessage(value);},
        terminate() {terminated = true; return thread.terminate();},
      };
    }});
  t.after(() => client.dispose());
  return {client, data, get terminated() {return terminated;}};
}

test('real worker snapshots, acknowledges and verifies all six palette selections', async t => {
  const {client, data} = workerClient(t);
  for (const appearance of palettes) {
    data.options = {...data.options, appearance};
    const pending = client.render(source, {scale: 1}, data); data.options.appearance = 'light';
    const preview = await pending;
    assert.equal(preview.appearance, appearance); assert.match(preview.html, /renderHtmlConfiguredAppearance/);
    for (const format of ['html', 'pdf', 'svg', 'epub']) {
      data.options = {...data.options, appearance};
      const pending = client.exportDocument(format, source, data); data.options.appearance = 'light';
      const output = await pending;
      assert.equal(output.appearance, appearance);
      assert.match(new TextDecoder().decode(output.bytes), new RegExp('"' + appearance + '"\\]'));
    }
    data.options = {...data.options, appearance};
    const pendingReport = client.analyzeDocument('layout', source, data); data.options.appearance = 'light';
    const verified = await pendingReport;
    assert.equal(verified.appearance, appearance); assert.equal(verified.report.appearance, appearance);
    assert.equal(verified.report.digest, 'fnv1a64:0123456789abcdef');
    assert.deepEqual(verified.report.adapter_request.args.slice(36), [null, null, appearance]);
  }
  delete data.options.appearance;
  assert.equal(Object.hasOwn(await client.exportDocument('pdf', source, data), 'appearance'), false);
});

test('cold queued default requests cannot acquire a caller palette before worker readiness', async t => {
  for (const operation of ['render', 'export', 'layout']) {
    const f = workerClient(t);
    const pending = operation === 'render' ? f.client.render(source, {scale: 1}, f.data)
      : operation === 'export' ? f.client.exportDocument('pdf', source, f.data)
      : f.client.analyzeDocument('layout', source, f.data);
    f.data.options.appearance = 'dark';
    const output = await pending;
    assert.equal(Object.hasOwn(output, 'appearance'), false);
    const content = operation === 'render' ? output.html : new TextDecoder().decode(output.bytes);
    assert.doesNotMatch(content, /ConfiguredAppearance/);
    if (operation === 'layout') assert.equal(Object.hasOwn(output.report, 'appearance'), false);
  }
});

test('worker rejects a runtime that ignores the persisted palette', async t => {
  function legacyFactory() {
    return {settings: {}, diagnostics: [], html() {return '<html><head></head><body>Old</body></html>';}};
  }
  const {client, data} = workerClient(t, {appearance: 'dark'}, {factory: legacyFactory});
  await assert.rejects(client.render(source, {scale: 1}, data), unsupported);
});

for (const operation of ['render', 'export', 'layout']) for (const forged of [undefined, 'light']) {
  test(`${operation} refuses a ${forged === undefined ? 'missing' : 'conflicting'} worker palette before exposure`, async t => {
    const f = workerClient(t, {appearance: 'charcoal'}, {tamper(value) {
      if (value.type !== 'result') return;
      if (forged === undefined) delete value.appearance; else value.appearance = forged;
    }});
    const promise = operation === 'render' ? f.client.render(source, {scale: 1}, f.data)
      : operation === 'export' ? f.client.exportDocument('pdf', source, f.data)
      : f.client.analyzeDocument('layout', source, f.data);
    await assert.rejects(promise, {code: operation === 'render' ? 'PREVIEW_PROTOCOL' : operation === 'export' ? 'EXPORT_PROTOCOL' : 'ANALYSIS_PROTOCOL'});
    assert.equal(f.client.closed, true); assert.equal(f.terminated, true);
  });
}

test('layout worker report cannot conflict with its valid palette envelope', async t => {
  const f = workerClient(t, {appearance: 'charcoal'}, {tamper(value) {
    if (value.kind !== 'layout' || value.type !== 'result') return;
    const report = JSON.parse(new TextDecoder().decode(value.bytes)); report.appearance = 'dark';
    value.bytes = utf8.encode(JSON.stringify(report));
  }});
  await assert.rejects(f.client.analyzeDocument('layout', source, f.data), {code: 'ANALYSIS_PROTOCOL'});
  assert.equal(f.client.closed, true);
});
