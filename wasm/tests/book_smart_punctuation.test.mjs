// Real facade, retained cache, publication coordinator and Node worker threads.
// Explicit generated/native ABI doubles expose argument delivery and receipts;
// native Markdown semantics and PDF bytes are independently covered in Rust.
import assert from "node:assert/strict";
import test from "node:test";
import { readFile } from "node:fs/promises";
import { Worker } from "node:worker_threads";
import { createBookWorkerClient } from "../book_worker.mjs";
import { prepareBookInput, parseBookLinkReport, bookTextBytes } from "../book_session.mjs";
import { createBookPublicationClient, createBookPublicationLinkCheck,
  createBookPublicationRetainedLinkCheck } from "../book_publication.mjs";
import { renderBookPreview, parseBookPreview } from "../book_site_preview.mjs";
import { parseBookPdfVerificationReport } from "../book_pdf_verification.mjs";
import { punctuationFixture } from "./book_smart_punctuation_fixture.mjs";
import { zip } from "./book_retained_fixture.mjs";

const files = () => [{ path: "chapter.md", source: '# "Before" -- ...\r\n\r\n\\"literal\\" and `--`' }];
const resources = () => [{ path: "part.md", source: '"Included" -- ...\r\n' }];
const decode = output => JSON.parse(new TextDecoder().decode(output.bytes));
const deferred = () => { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; };
const wrapper = await readFile(new URL("../franken_markdown.js", import.meta.url), "utf8");
const dataModule = source => "data:text/javascript;base64," + Buffer.from(source).toString("base64");
let serial = 0;

async function facade({ supported = true, short = false } = {}) {
  const source = [
    `// Explicit binding double ${++serial}`,
    "export const state = { calls: [], loads: 0, frees: 0, hold: null, failure: null };",
    "export default async function init() { state.loads++; await state.hold; }",
    `function result(name,args) {
      state.calls.push({name,args}); if(state.failure) throw state.failure;
      if(name.includes('SitePublication')) return Uint8Array.of(80,75,3,4,1);
      return {bytes: new TextEncoder().encode('native-double'),format:'book-pdf',mimeType:'application/pdf',extension:'pdf',
        sourceLength:args[1].join('').length,diagnosticsJson:()=> '[]',free(){state.frees++;}};
    }`,
  ];
  for (const [name, count] of [
    ["renderBookPdf", 8], ["renderBookPdfConfiguredSources", 42], ["renderBookPdfConfiguredProfiled", 39],
    ["renderBookSitePublication", 23], ["renderBookSitePublicationProfiled", 24],
    ...(supported ? [["renderBookPdfConfiguredSourceOptions", short ? 42 : 43],
      ["renderBookSitePublicationSource", short ? 24 : 25]] : []),
  ]) {
    source.push(`export const ${name} = (...args) => result(${JSON.stringify(name)},args);`);
    source.push(`Object.defineProperty(${name},'length',{value:${count}});`);
  }
  for (const name of ["renderEpubConfigured", "renderHtmlConfiguredAdvanced", "renderPdfConfiguredMulti",
    "renderSvgConfigured", "accessibilityAudit", "capabilities", "documentStats", "renderSemanticDiffHtml",
    "searchIndex", "semanticDiff"])
    source.push(`export function ${name}() { throw new Error('Unrelated binding'); }`);
  const url = dataModule(source.join("\n"));
  let body = wrapper.replaceAll('"./pkg/franken_markdown.js"', JSON.stringify(url));
  for (const name of ["pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    body = body.replaceAll(`"./${name}"`, JSON.stringify(new URL(`../${name}`, import.meta.url).href));
  return { api: await import(dataModule(body)), state: (await import(url)).state };
}

for (const [method, binding, count, profileAt, includesAt, imagesAt] of [
  ["renderBookPdf", "renderBookPdfConfiguredSourceOptions", 43, 38, 40, 10],
  ["renderBookSite", "renderBookSitePublicationSource", 25, 23, 3, 14],
]) {
  test(`${method} uses the source-aware binding with every selected grammar`, async () => {
    const f = await facade();
    for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
      const output = await f.api[method](files(), { smartPunctuation: true, profile, includeSources: resources() });
      const call = f.state.calls.at(-1);
      assert.equal(call.name, binding); assert.equal(call.args.length, count);
      assert.equal(call.args.at(-1), true); assert.equal(call.args[profileAt], profile);
      assert.deepEqual(call.args[includesAt], resources().map(file => file.source));
      assert.equal(output.smartPunctuation, true); assert.equal(output.profile, profile);
      assert.equal(Object.isFrozen(output), true);
    }
  });
  for (const warm of [false, true]) test(`${method} snapshots punctuation and exact resources before ${warm ? "warm" : "cold"} await`, async () => {
    const f = await facade(), hold = deferred();
    if (warm) await f.api.init(); else f.state.hold = hold.promise;
    const chapters = files(), included = resources(), image = Uint8Array.of(9, 1, 2, 8);
    let enabled = true, reads = 0;
    const options = { profile: "commonmark-gfm", includeSources: included,
      get smartPunctuation() { reads++; return enabled; },
      pdfImages: [{ destination: "figure.svg", bytes: image.subarray(1, 3) }] };
    const pending = f.api[method](chapters, options);
    enabled = false; chapters[0].source = "Changed"; included[0].source = "Changed include"; image.fill(7);
    hold.resolve();
    const output = await pending, call = f.state.calls[0];
    assert.equal(reads, 1); assert.equal(output.smartPunctuation, true);
    assert.equal(call.args[1][0], files()[0].source);
    assert.equal(call.args[includesAt][0], resources()[0].source);
    assert.deepEqual([...call.args[imagesAt]], [1, 2]);
  });
  test(`${method} refuses missing or short source bindings before source or asset reads`, async () => {
    for (const fixture of [{ supported: false }, { short: true }]) {
      const f = await facade(fixture);
      const source = [{ get path() { assert.fail("source must remain unread"); } }];
      await assert.rejects(f.api[method](source, { smartPunctuation: true,
        get pdfImages() { assert.fail("assets must remain unread"); } }), { code: "UNSUPPORTED_WASM_PACKAGE" });
      assert.equal(f.state.loads, 0); assert.equal(f.state.calls.length, 0);
    }
  });
  test(`${method} preserves literal defaults and never retries failed native work`, async () => {
    const f = await facade({ supported: false });
    const ordinary = await f.api[method](files());
    const baseline = f.state.calls[0];
    for (const smartPunctuation of [undefined, false]) {
      const output = await f.api[method](files(), { smartPunctuation });
      assert.deepEqual(f.state.calls.at(-1), baseline);
      assert.equal(Object.hasOwn(output, "smartPunctuation"), false);
    }
    assert.equal(Object.hasOwn(ordinary, "smartPunctuation"), false);
    const current = await facade(); current.state.failure = "native refusal";
    await assert.rejects(current.api[method](files(), { smartPunctuation: true }), /native refusal/);
    assert.equal(current.state.calls.length, 1);
  });
}

function threaded(t, { retainBook = false, tamper, old = false } = {}) {
  const endpoints = [], sent = [], stops = [];
  const client = createBookWorkerClient({ retainBook, timeoutMs: 10000, workerFactory() {
    const worker = new Worker(new URL("./book_smart_punctuation_fixture.mjs", import.meta.url), { workerData: { old } });
    const listeners = new Map();
    const endpoint = {
      postMessage(data, transfer) { sent.push(structuredClone(data)); worker.postMessage(data, transfer); },
      addEventListener(kind, callback) {
        const handler = kind === "message" ? data => { tamper?.(data); callback({ data }); } : error => callback({ error });
        if (!listeners.has(kind)) listeners.set(kind, new Map());
        listeners.get(kind).set(callback, handler); worker.on(kind, handler);
      },
      removeEventListener(kind, callback) {
        const handler = listeners.get(kind)?.get(callback);
        if (handler) worker.off(kind, handler); listeners.get(kind)?.delete(callback);
      },
      terminate() { const done = worker.terminate(); stops.push(done); return done; },
    };
    endpoints.push(endpoint); return endpoint;
  } });
  t.after(async () => { client.dispose(); await Promise.all(stops); });
  return { client, sent, endpoints };
}

for (const format of ["pdf", "epub", "site", "chapter-preview", "pdf-verification", "links", "diagnostics", "search-index"])
  test(`real worker preserves smart source policy for ${format}`, async t => {
    const f = threaded(t), chapters = files(), options = { smartPunctuation: true, profile: "commonmark-gfm", includeSources: resources() };
    const pending = f.client.render(chapters, format, options);
    chapters[0].source = "Host edit"; options.smartPunctuation = false; options.includeSources[0].source = "Host include edit";
    const output = await pending;
    assert.equal(output.smartPunctuation, true);
    assert.equal(f.sent[0].options.smartPunctuation, true);
    assert.equal(f.sent[0].files[0].source, files()[0].source);
    assert.equal(f.sent[0].options.includeSources[0].source, resources()[0].source);
    if (["pdf", "epub", "site"].includes(format)) assert.equal(decode(output).settings.smartPunctuation, true);
    if (format === "pdf-verification") {
      const report = parseBookPdfVerificationReport(output.bytes);
      assert.equal(JSON.parse(report.layout.pages[0].runs[0].text).settings.smartPunctuation, true);
    }
    if (format === "search-index") assert.equal(JSON.parse(output.index.chapters[0].index.entries[0].text).smartPunctuation, true);
  });

test("retained worker deltas preserve policy without resending settings", async t => {
  const f = threaded(t, { retainBook: true });
  await f.client.render(files(), "pdf", { smartPunctuation: true, includeSources: resources() });
  const edit = await f.client.renderSourceUpdate([{ path: "part.md", source: '"Changed include"' }], "epub",
    { expectedRevision: f.client.retainedInputRevision });
  assert.equal(edit.smartPunctuation, true); assert.equal(decode(edit).settings.smartPunctuation, true);
  for (const format of ["site", "chapter-preview", "pdf-verification", "links"]) {
    const output = await f.client.renderSourceUpdate([], format, { expectedRevision: f.client.retainedInputRevision });
    assert.equal(output.smartPunctuation, true);
    assert.equal(Object.hasOwn(f.sent.at(-1), "options"), false);
  }
  assert.equal(f.endpoints.length, 1);
});

for (const key of ["bookSmartPunctuation", "smartPunctuation"])
  test(`a worker cannot omit ${key} on an acknowledged smart capture`, async t => {
    const f = threaded(t, { retainBook: true, tamper: data => { if (!data.error) delete data[key]; } });
    await assert.rejects(f.client.render(files(), "pdf", { smartPunctuation: true }),
      { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
    assert.equal(f.client.retainedInputRevision, null);
  });

test("old native support fails explicitly through a real worker while false stays compatible", async t => {
  const f = threaded(t, { old: true });
  await assert.rejects(f.client.render(files(), "pdf", { smartPunctuation: true }),
    { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  const ordinary = await f.client.render(files(), "pdf", { smartPunctuation: false });
  assert.equal(Object.hasOwn(ordinary, "smartPunctuation"), false);
});

test("retained native and output caches rebuild on punctuation changes and preserve source edits", async () => {
  const f = punctuationFixture(), smart = prepareBookInput(files(), { smartPunctuation: true });
  try {
    const one = await f.cache.render(smart.files, smart.options, "pdf");
    const two = await f.cache.render(smart.files, smart.options, "pdf");
    assert.equal(one.smartPunctuation, true); assert.equal(two.smartPunctuation, true);
    assert.equal(f.state.created, 1); assert.equal(f.cache.cacheStats.hits, 1);
    const edited = prepareBookInput([{ path: "chapter.md", source: '"Edited"' }], { smartPunctuation: true });
    const changed = await f.cache.render(edited.files, edited.options, "site");
    assert.equal(changed.smartPunctuation, true); assert.equal(f.state.created, 1); assert.equal(f.state.updates, 1);
    const literal = prepareBookInput(edited.files, { smartPunctuation: false });
    const plain = await f.cache.render(literal.files, literal.options, "pdf");
    assert.equal(Object.hasOwn(plain, "smartPunctuation"), false); assert.equal(f.state.created, 2);
    await f.cache.render(smart.files, smart.options, "pdf");
    assert.equal(f.state.created, 3); assert.equal(f.cache.cacheStats.hits, 1);
  } finally { f.cache.clear(); }
  assert.equal(f.state.freed, 3);
});

test("strict multi-format publication checks and verifies the same smart capture", async t => {
  const clients = [];
  const create = retainBook => { const f = threaded(t, { retainBook }); clients.push(f); return f.client; };
  const publisher = createBookPublicationClient({ captureInput: prepareBookInput,
    createClient: () => create(true),
    checkLinks: createBookPublicationLinkCheck({ createClient: () => create(false), parseReport: parseBookLinkReport, textBytes: bookTextBytes }),
    checkRetainedLinks: createBookPublicationRetainedLinkCheck({ parseReport: parseBookLinkReport }),
  });
  t.after(() => publisher.dispose());
  const options = { smartPunctuation: true, includeSources: resources() };
  const publication = await publisher.render(files(), ["pdf", "epub", "site"], options, {
    strictLinks: true, strictPdf: true, onProgress() { options.smartPunctuation = false; },
  });
  assert.equal(publication.outputs.length, 3);
  assert(publication.outputs.every(output => output.smartPunctuation === true));
  assert.equal(publication.linkReport.summary.findings, 0);
  assert.equal(JSON.parse(publication.pdfReport.layout.pages[0].runs[0].text).settings.smartPunctuation, true);
  assert(clients.every(f => f.sent[0].options.smartPunctuation === true));
});

test("the full-site preview propagates an actual punctuation receipt and refuses stale exporters", async () => {
  const bytes = zip([["index.html", "fixture"], ["search-index.json", JSON.stringify({ schema: "fmd-book-search-index-v1",
    chapters: [{ source: "chapter.md", title: "Fixture", page: "chapter.html" }] })], ["chapter.html", "<p>Native fixture</p>"]]);
  const output = await renderBookPreview({ renderBookSite: async () => ({ bytes, sourceLength: 12, smartPunctuation: true }) },
    files(), { smartPunctuation: true });
  assert.equal(output.smartPunctuation, true); assert.equal(parseBookPreview(output.bytes).pages[0].html, "<p>Native fixture</p>");
  await assert.rejects(renderBookPreview({ renderBookSite: async () => ({ bytes, sourceLength: 12 }) },
    files(), { smartPunctuation: true }), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
});
