import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import test from 'node:test';

const controller = await readFile(new URL('../src/interactive_controller.js', import.meta.url), 'utf8');
const start = controller.indexOf('  function installDocumentLab() {');
const end = controller.indexOf('\n\n  installSettings();', start);
assert.ok(start > 0 && end > start);
const documentLabSource = controller.slice(start, end);

// Small explicit DOM/native boundary doubles. The search, navigation,
// invalidation, report UI and event handlers below are the exact shipped
// installDocumentLab function, not another implementation of those behaviors.
class Element extends EventTarget {
  constructor(tag, document) {
    super(); this.tagName = tag.toUpperCase(); this.ownerDocument = document;
    this.children = []; this.attributes = new Map(); this.style = {};
    this.hidden = false; this.disabled = false; this.value = ''; this._text = '';
    this.classList = {remove() {}};
  }
  appendChild(node) {
    if (node.tagName === '#FRAGMENT') {
      for (const child of [...node.children]) this.appendChild(child);
      return node;
    }
    if (node.parentNode) node.parentNode.children.splice(node.parentNode.children.indexOf(node), 1);
    this.children.push(node); node.parentNode = this; return node;
  }
  insertBefore(node, before) {
    node.parentNode = this; this.children.splice(this.children.indexOf(before), 0, node); return node;
  }
  replaceChildren(...nodes) {
    for (const child of this.children) child.parentNode = null;
    this.children = []; this._text = '';
    for (const node of nodes) this.appendChild(node);
  }
  set textContent(value) { this.replaceChildren(); this._text = String(value); }
  get textContent() { return this._text + this.children.map(node => node.textContent).join(''); }
  setAttribute(key, value) { this.attributes.set(key, String(value)); }
  getAttribute(key) { return this.attributes.get(key); }
  removeAttribute(key) { this.attributes.delete(key); }
  remove() { if (this.parentNode) this.parentNode.children.splice(this.parentNode.children.indexOf(this), 1); }
  querySelector(selector) {
    if (selector === ':scope > iframe') return this.children.find(node => node.tagName === 'IFRAME') ?? null;
    const id = [...selector.matchAll(/#([\w-]+)/g)].at(-1)?.[1];
    if (id) return descendants(this).find(node => node.id === id) ?? null;
    if (/^[a-z]+$/.test(selector)) return descendants(this).find(node => node.tagName === selector.toUpperCase()) ?? null;
    throw Error('Unexpected fixture selector ' + selector);
  }
  cloneNode(deep) {
    const copy = new Element(this.tagName, this.ownerDocument);
    copy.id = this.id; copy._text = this._text; copy.attributes = new Map(this.attributes);
    if (deep) for (const child of this.children) copy.appendChild(child.cloneNode(true));
    return copy;
  }
  get outerHTML() {
    const escape = value => String(value).replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');
    const text = this.tagName === 'SCRIPT' ? this._text : escape(this._text);
    const attributes = [...this.attributes, ...(this.id ? [['id', this.id]] : [])]
      .map(([key, value]) => ` ${key}="${escape(value)}"`).join('');
    return `<${this.tagName}${attributes}>${text}${this.children.map(child => child.outerHTML).join('')}</${this.tagName}>`;
  }
  focus() { this.ownerDocument.activeElement = this; }
  scrollIntoView(options) { this.scrolled = (this.scrolled ?? 0) + 1; this.scrollOptions = options; }
  click() { if (!this.disabled) this.dispatchEvent(new Event('click')); }
}
function descendants(node) { return node.children.flatMap(child => [child, ...descendants(child)]); }
function documentFixture() {
  const doc = {createElement(tag) { return new Element(tag, doc); },
    createDocumentFragment() { return new Element('#fragment', doc); },
    getElementById(id) { return [this.body, ...descendants(this.body)].find(node => node.id === id) ?? null; },
    querySelector(selector) {
      if (selector === 'body > .fmd-app-header') return this.header;
      return this.body.querySelector(selector);
    }};
  doc.documentElement = doc.createElement('html');
  doc.body = doc.documentElement.appendChild(doc.createElement('body'));
  doc.header = doc.body.appendChild(doc.createElement('header'));
  return doc;
}
const report = (source, profile, entries) => ({schema: 'fmd-search-index-v1', fullContent: true,
  ...(profile === undefined ? {} : {profile}), entries: entries ?? [
    {kind: 'paragraph', anchor: '', text: 'Preamble needle'},
    {kind: 'heading', level: 3, anchor: 'constructor', text: 'Heading 中𝄞'},
    {kind: 'paragraph', anchor: 'constructor', text: 'Code: const a+b = [literal]; table needle'},
    {kind: 'paragraph', anchor: 'fn-note', text: 'Note needle'},
  ], fixture_source: source});
function packet(source, profile, entries) {
  const value = report(source, profile, entries);
  return {kind: 'search', mimeType: 'application/json', report: value,
    bytes: new TextEncoder().encode(JSON.stringify(value))};
}
const flush = async () => { for (let i = 0; i < 10; i++) await Promise.resolve(); };
function harness({source = '\ufeff# Source 中𝄞\r\n', profile, entries, formats = ['search'], deferred = false} = {}) {
  const document = documentFixture(), frameDocument = documentFixture();
  frameDocument.URL = 'about:srcdoc'; frameDocument.readyState = 'complete';
  for (const [tag, id] of [['h3', 'constructor'], ['aside', 'fn-note'], ['h2', 'btn-export-pdf']]) {
    const node = frameDocument.body.appendChild(frameDocument.createElement(tag)); node.id = id;
  }
  const pdf = document.header.appendChild(document.createElement('button')); pdf.id = 'btn-export-pdf';
  const settings = document.header.appendChild(document.createElement('button')); settings.id = 'btn-document-settings';
  const preview = document.body.appendChild(document.createElement('main'));
  const frame = preview.appendChild(document.createElement('iframe')); frame.contentDocument = frameDocument;
  const env = {source, document, preview, window: new EventTarget(), downloads: [], jobs: [], errors: [],
    render: () => true, native: {analysisFormats: formats, settings: Object.freeze({profile}), documentRevision: 0,
      cancelAnalysis() { env.cancelled = (env.cancelled ?? 0) + 1; },
      analyzeDocument(kind, captured, current) {
        const job = {kind, captured, current}; env.jobs.push(job);
        return deferred ? new Promise((resolve, reject) => Object.assign(job, {resolve, reject}))
          : Promise.resolve(packet(captured, this.settings.profile, entries));
      }}};
  const install = new Function('env', `
    const {native,document,window,preview} = env;
    const workerExports = true, settingsController = null, pendingExport = null;
    const publicationFormats = {pdf: {button:'btn-export-pdf'}};
    let documentLab = null, previewSuspended = false, previewComposing = false, lastRenderedSource = null;
    const currentSource = () => env.source;
    const renderCurrent = () => {
      const source = env.source;
      return Promise.resolve(env.render()).then(value => { if(value !== false) lastRenderedSource = source; return value; });
    };
    const download = (...args) => env.downloads.push(args);
    const attempt = fn => {try {return fn();} catch(error) {env.errors.push(error);}};
    ${documentLabSource}
    installDocumentLab();
    return {get lab() {return documentLab;},
      suspend() {previewSuspended = true; documentLab.invalidate('suspended');},
      compose() {previewComposing = true; documentLab.invalidate('composing');}};
  `);
  const controls = install(env);
  const get = id => document.getElementById(id);
  const query = value => {get('fmd-lab-search-query').value = value; get('fmd-lab-search-query').dispatchEvent(new Event('input'));};
  return {...env, env, controls, get, query, frame, frameDocument,
    async index() {get('btn-lab-search').click(); await flush();},
    async find(value) {query(value); get('btn-lab-search-find').click(); await flush();},
    rows() {return get('fmd-lab-search-results').children;}};
}

test('search consumes the exact native report, matches literal Unicode text and downloads original bytes', async () => {
  const h = harness({profile: 'gfm-plus'}); await h.index();
  assert.equal(h.env.jobs[0].captured, h.env.source);
  await h.find('NEEDLE'); assert.equal(h.rows().length, 3);
  for (const query of ['a+b', '[literal]', '中𝄞']) {
    await h.find(query); assert.equal(h.rows().length, 1, query);
  }
  await h.find('.*'); assert.equal(h.rows().length, 0);
  h.get('btn-lab-download').click();
  assert.equal(h.env.downloads.length, 1);
  assert.equal(h.env.downloads[0][2], 'search.json');
  const downloaded = JSON.parse(new TextDecoder().decode(h.env.downloads[0][0]));
  assert.equal(downloaded.fixture_source, h.env.source); assert.equal(downloaded.profile, 'gfm-plus');
});

test('index and excerpts are plain text, visible matches are bounded, and downloads retain all entries', async () => {
  const entries = Array.from({length: 215}, () => ({kind: 'paragraph', anchor: 'constructor',
    text: '<img src=x onerror=alert(1)> ' + 'x'.repeat(80) + '𝄞' + 'y'.repeat(79) + 'needle' + '𝄞'.repeat(90)}));
  const h = harness({entries}); await h.index(); await h.find('needle');
  assert.equal(h.rows().length, 200);
  assert.match(h.get('fmd-lab-search-status').textContent, /215 matching content entries; showing the first 200/);
  for (const row of h.rows()) {
    assert.deepEqual(row.children.map(node => node.tagName), ['BUTTON', 'P']);
    assert.ok(Array.from(row.children[1].textContent).every(char => {
      const cp = char.codePointAt(0); return cp < 0xd800 || cp > 0xdfff;
    }));
  }
  await h.find('<img'); assert.match(h.rows()[0].textContent, /<img src=x onerror=alert\(1\)>/);
  assert.ok(descendants(h.get('fmd-lab-output')).every(node => !['IMG', 'SCRIPT', 'A'].includes(node.tagName)));
  h.get('btn-lab-download').click();
  assert.equal(JSON.parse(new TextDecoder().decode(h.env.downloads[0][0])).entries.length, 215);
});

test('navigation centers native note/heading targets and aligns document start to the preview top', async () => {
  const h = harness({entries: [
    {kind: 'heading', level: 3, anchor: 'constructor', text: 'heading'},
    {kind: 'paragraph', anchor: 'fn-note', text: 'note'},
    {kind: 'paragraph', anchor: 'btn-export-pdf', text: 'collision'},
    {kind: 'paragraph', anchor: '', text: 'preamble'},
    {kind: 'paragraph', anchor: 'javascript:alert(1)', text: 'unsafe'},
  ]}); await h.index();
  for (const [query, id] of [['heading', 'constructor'], ['note', 'fn-note'], ['collision', 'btn-export-pdf']]) {
    await h.find(query); h.rows()[0].children[0].click(); await flush();
    assert.equal(h.frameDocument.activeElement.id, id);
    assert.deepEqual(h.frameDocument.activeElement.scrollOptions, {block: 'center'});
    assert.equal(h.get('btn-export-pdf').scrolled, undefined);
  }
  await h.find('preamble'); h.rows()[0].children[0].click(); await flush();
  assert.equal(h.frameDocument.activeElement, h.frameDocument.body);
  assert.deepEqual(h.frameDocument.body.scrollOptions, {block: 'start'});
  await h.find('unsafe'); h.rows()[0].children[0].click(); await flush();
  assert.match(h.get('fmd-lab-status').textContent, /not available/);
  assert.equal(h.env.downloads.length, 0);
});

test('pending navigation is retired by query edits, silent query changes, closure and preview replacement', async () => {
  for (const change of ['input', 'silent', 'close', 'replace']) {
    const h = harness(); await h.index(); await h.find('Code');
    let release; h.env.render = () => new Promise(resolve => {release = resolve;});
    h.rows()[0].children[0].click(); await flush();
    if (change === 'input') h.query('changed');
    if (change === 'silent') h.get('fmd-lab-search-query').value = 'changed';
    if (change === 'close') h.get('btn-lab-close').click();
    if (change === 'replace') {h.env.source = h.env.source.replace('Source', 'Change');}
    release(true); await flush();
    assert.equal(h.frameDocument.getElementById('constructor').scrolled, undefined, change);
  }
});

test('a changed iframe while navigation waits for load cannot receive stale search focus', async () => {
  const h = harness(); await h.index(); await h.find('Code');
  h.frameDocument.readyState = 'loading';
  h.rows()[0].children[0].click(); await flush();
  const replacement = h.env.document.createElement('iframe'); replacement.contentDocument = h.frameDocument;
  h.env.preview.replaceChildren(replacement);
  h.frameDocument.readyState = 'complete'; h.frame.dispatchEvent(new Event('load')); await flush();
  assert.equal(h.frameDocument.getElementById('constructor').scrolled, undefined);
});

test('query composition and malformed or overlong input cannot publish matches', async () => {
  const h = harness(); await h.index(); await h.find('needle');
  const query = h.get('fmd-lab-search-query');
  query.dispatchEvent(new Event('compositionstart'));
  h.get('btn-lab-search-find').click(); assert.equal(h.rows().length, 0);
  query.dispatchEvent(new Event('compositionend'));
  await h.find('needle'); assert.equal(h.rows().length, 3);
  for (const value of ['\ud800', 'a'.repeat(257)]) {
    await h.find(value); assert.equal(h.rows().length, 0);
    assert.match(h.get('fmd-lab-search-status').textContent, /at most 256/);
  }
});

test('same-length source edits and grammar changes retire completed search before matching or downloading', async () => {
  for (const change of ['source', 'profile']) {
    const h = harness(); await h.index();
    if (change === 'source') h.env.source = h.env.source.replace('Source', 'Change');
    else h.env.native.settings = Object.freeze({profile: 'commonmark-gfm'});
    await h.find('needle');
    assert.equal(h.get('fmd-lab-output').textContent, '');
    assert.equal(h.get('btn-lab-download').disabled, true);
    h.get('btn-lab-download').click(); assert.equal(h.env.downloads.length, 0);
  }
});

test('pending search is cancelled on lifecycle/source changes and late results cannot overwrite a newer search', async () => {
  for (const action of ['cancel', 'invalidate', 'suspend', 'compose', 'close']) {
    const h = harness({deferred: true}); await h.index();
    assert.equal(h.get('btn-export-pdf').disabled, true);
    const job = h.env.jobs[0];
    if (action === 'cancel') h.get('btn-lab-cancel').click();
    else if (action === 'close') h.get('btn-lab-close').click();
    else if (action === 'invalidate') h.controls.lab.invalidate();
    else h.controls[action]();
    job.resolve(packet(job.captured)); await flush();
    assert.equal(h.get('fmd-lab-output').textContent, '', action);
    assert.equal(h.get('btn-lab-download').disabled, true, action);
    assert.equal(h.get('btn-export-pdf').disabled, false, action);
    assert.equal(h.env.cancelled, 1, action);
  }
  const h = harness({deferred: true}); await h.index();
  const old = h.env.jobs[0]; h.controls.lab.invalidate(); await h.index();
  h.env.jobs[1].resolve(packet(h.env.source)); await flush();
  old.reject(new Error('late failure')); await flush();
  assert.match(h.get('fmd-lab-status').textContent, /Analysis complete/);
  await h.find('needle'); assert.equal(h.rows().length, 3);
});

test('silent source changes and mismatched grammar receipts reject a finished native index', async () => {
  for (const change of ['source', 'profile']) {
    const h = harness({deferred: true}); await h.index();
    const job = h.env.jobs[0];
    if (change === 'source') h.env.source = h.env.source.replace('Source', 'Change');
    job.resolve(packet(job.captured, change === 'profile' ? 'gfm-plus' : undefined)); await flush();
    assert.equal(h.get('fmd-lab-output').textContent, '');
    assert.equal(h.get('btn-lab-download').disabled, true);
    assert.match(h.get('fmd-lab-status').textContent, /Analysis (cancelled|failed)/);
  }
});

test('actual workspace serializer strips the derived index/query UI and preserves exact source and committed payload', async () => {
  const h = harness({profile: 'gfm-plus'}); await h.index(); await h.find('needle');
  for (const [tag, id] of [['script', 'fmd-raw-source'], ['script', 'fmd-native-runtime'],
    ['textarea', 'fmd-editor'], ['aside', 'stats-drawer'], ['span', 'fmd-save-status']]) {
    h.env.document.body.appendChild(h.env.document.createElement(tag)).id = id;
  }
  const payload = JSON.stringify({version: 1, options: {profile: 'gfm-plus'}, bindings: 'fixture', wasm: 'fixture', images: []});
  h.get('fmd-native-runtime').textContent = payload;
  const saveSource = controller.slice(controller.indexOf('  function workspaceTextSize('),
    controller.indexOf("  document.getElementById('btn-save-markdown').addEventListener"));
  const serialize = new Function('env', `
    const {document,native} = env;
    const nativePayload = document.getElementById('fmd-native-runtime');
    const sourceAnchor = {}, workerExports = true;
    const currentSource = () => env.source;
    const download = (...args) => env.downloads.push(args);
    ${saveSource}
    return serializeWorkspace;
  `)(h.env);
  serialize(h.env.source);
  const html = h.env.downloads[0][0];
  assert.doesNotMatch(html, /<(ASIDE|BUTTON|INPUT|OL)[^>]*id="(?:fmd-document-lab|btn-document-lab|fmd-lab-search-query|fmd-lab-search-results)"/);
  const source = JSON.parse(html.match(/<SCRIPT id="fmd-raw-source">([\s\S]*?)<\/SCRIPT>/)[1]);
  const saved = JSON.parse(html.match(/<SCRIPT id="fmd-native-runtime">([\s\S]*?)<\/SCRIPT>/)[1]);
  assert.equal(source, h.env.source); assert.equal(saved.options.profile, 'gfm-plus');
  assert.equal(JSON.stringify(saved), payload);
  assert.equal(h.rows().length, 3, 'saving mutates only the detached clone');
});

test('older workspaces keep supported analysis controls without advertising full-content search', () => {
  const h = harness({formats: ['stats']});
  assert.equal(h.get('btn-lab-search').hidden, true);
  assert.equal(h.get('btn-lab-stats').hidden, false);
  assert.equal(h.get('btn-lab-stats').disabled, false);
});
