// Real generated-WASM integration. No renderer, parser, binding or report doubles.
// After building the matching package on a configured DSR host:
//   node wasm/book_smart_punctuation_smoke.mjs [PACKAGE_DIRECTORY]
// Only the Node worker transport and independent ZIP reader are host adapters.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { inflateRawSync } from "node:zlib";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";

const entry = (directory, name) => pathToFileURL(path.join(directory, name));
const encode = text => new TextEncoder().encode(text);
const decode = bytes => new TextDecoder("utf-8", { fatal: true }).decode(bytes);
const json = output => JSON.parse(decode(output.bytes));
const chapters = () => [
  { path: "start.md", source: '# "Start" -- ...\r\n\r\n{{#include parts/prose.md}}\r\n' },
  { path: "target.md", source: '{{#include parts/headings.md}}\n' },
];
const includes = () => [
  { path: "parts/prose.md", source: 'He said "it\'s done"... a\\-\\-b &quot;plain&quot; and `raw--code`.\r\n\r\n'
    + '[first](../target.md#a-b) [second](../target.md#ab).\r\n' },
  { path: "parts/headings.md", source: '# A--B\n\n# AB\n\n[first](#a-b) [second](#ab).\n\nTerm\n: Definition...\n' },
];
const settings = (resources = includes(), smartPunctuation = true) => ({
  smartPunctuation, profile: "commonmark-gfm", includeSources: resources,
  title: "Pinned--metadata...", toc: false, pageNumbers: false,
});

// Decode tiny engine-produced classic ZIPs independently from the package.
function unzip(bytes) {
  const zip = Buffer.from(bytes), end = zip.length - 22;
  assert(end >= 0); assert.equal(zip.readUInt32LE(end), 0x06054b50);
  assert.equal(zip.readUInt16LE(end + 20), 0);
  const count = zip.readUInt16LE(end + 10), result = new Map();
  let at = zip.readUInt32LE(end + 16);
  assert.equal(at + zip.readUInt32LE(end + 12), end);
  for (let index = 0; index < count; index++) {
    assert(at + 46 <= end); assert.equal(zip.readUInt32LE(at), 0x02014b50);
    const method = zip.readUInt16LE(at + 10), compressed = zip.readUInt32LE(at + 20);
    const expanded = zip.readUInt32LE(at + 24), nameSize = zip.readUInt16LE(at + 28);
    const extra = zip.readUInt16LE(at + 30), comment = zip.readUInt16LE(at + 32), local = zip.readUInt32LE(at + 42);
    const name = zip.subarray(at + 46, at + 46 + nameSize).toString("utf8");
    assert(!result.has(name)); assert(local + 30 <= at); assert.equal(zip.readUInt32LE(local), 0x04034b50);
    const start = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
    assert(start + compressed <= at); assert(expanded < 16 * 1024 * 1024);
    assert(method === 0 || method === 8);
    const body = zip.subarray(start, start + compressed);
    const content = method === 8 ? inflateRawSync(body, { maxOutputLength: expanded || 1 }) : body;
    assert.equal(content.length, expanded); result.set(name, content);
    at += 46 + nameSize + extra + comment;
  }
  assert.equal(at, end);
  return result;
}

function assertSmartHtml(start, target) {
  assert(start.includes("“Start” – …"), "source heading must receive smart punctuation");
  assert(start.includes("“it’s done”… a--b \"plain\""), "escaped/entity punctuation must stay literal");
  assert(start.includes("<code>raw--code</code>"));
  assert(start.includes('href="target.html#ab">first'));
  assert(start.includes('href="target.html#ab-2">second'));
  assert(target.includes('id="ab"') && target.includes('id="ab-2"'));
  assert(target.includes('href="#ab">first') && target.includes('href="#ab-2">second'));
  assert(!target.includes("<dl>"), "the selected CommonMark dialect must reach source parsing");
}

function assertSourcePolicy(output) {
  assert.equal(output.smartPunctuation, true);
  assert.equal(Object.isFrozen(output), true);
}

async function initialize(directory) {
  const renderer = await import(entry(directory, "franken_markdown.js"));
  await renderer.init(await readFile(path.join(directory, "pkg/franken_markdown_bg.wasm")));
  return renderer;
}

async function workerMain() {
  const waiting = [], listeners = new Set();
  parentPort.on("message", data => {
    if (!listeners.size) waiting.push(data);
    else for (const listener of listeners) listener({ data });
  });
  globalThis.self = {
    addEventListener(kind, listener) {
      assert.equal(kind, "message"); listeners.add(listener);
      for (const data of waiting.splice(0)) queueMicrotask(() => listener({ data }));
    },
    postMessage(value, transfer) { parentPort.postMessage(value, transfer); },
  };
  await initialize(workerData.packageDir);
  await import(entry(workerData.packageDir, "book_worker_entry.js"));
}

function workerFactory(directory, stops) {
  return () => {
    const worker = new Worker(new URL(import.meta.url), { workerData: { packageDir: directory } });
    const listeners = new Map();
    return {
      postMessage: (value, transfer) => worker.postMessage(value, transfer),
      terminate() { const stopped = worker.terminate(); stops.push(stopped); return stopped; },
      addEventListener(kind, listener) {
        const wrapped = kind === "message" ? data => listener({ data }) : error => listener({ error });
        if (!listeners.has(kind)) listeners.set(kind, new Map());
        listeners.get(kind).set(listener, wrapped); worker.on(kind, wrapped);
      },
      removeEventListener(kind, listener) {
        const wrapped = listeners.get(kind)?.get(listener);
        if (wrapped) worker.off(kind, wrapped); listeners.get(kind)?.delete(listener);
      },
    };
  };
}

async function main() {
  const directory = path.resolve(process.argv[2] ?? fileURLToPath(new URL(".", import.meta.url)));
  const [renderer, bookApi, engine] = await Promise.all([
    import(entry(directory, "franken_markdown.js")), import(entry(directory, "book.js")),
    import(entry(directory, "pkg/franken_markdown.js")),
  ]);
  assert.equal(engine.FmdBook.newWithSourceOptions.length, 4);
  assert.equal(engine.FmdBook.fromSourcesWithOptions.length, 6);
  assert.equal(engine.FmdBook.prototype.setSmartPunctuation.length, 1);
  assert.equal(typeof Object.getOwnPropertyDescriptor(engine.FmdBook.prototype, "smartPunctuation")?.get, "function");
  assert.equal(engine.renderBookPdfConfiguredSourceOptions.length, 43);
  assert.equal(engine.renderBookSitePublicationSource.length, 25);

  const sources = chapters(), resources = includes(), owned = settings(resources);
  let selected = true, reads = 0;
  Object.defineProperty(owned, "smartPunctuation", { get() { reads++; return selected; } });
  const rootSources = chapters(), rootResources = includes();
  const rootOptions = settings(rootResources);
  // Start real asynchronous initialization, then admit both public wrappers
  // before it resolves. Host edits must not change the captured parse policy.
  const initializing = renderer.init(await readFile(path.join(directory, "pkg/franken_markdown_bg.wasm")));
  const pendingBook = bookApi.createBook(sources, owned);
  const pendingPdf = renderer.renderBookPdf(rootSources, rootOptions);
  selected = false; sources[0].source = "Host edit"; resources[0].source = "Host include edit";
  rootSources[0].source = "Host edit"; rootResources[0].source = "Host include edit"; rootOptions.smartPunctuation = false;
  const session = await pendingBook;
  const rootPdf = await pendingPdf;
  await initializing;
  assert.equal(reads, 1); assertSourcePolicy(rootPdf); assert.equal(decode(rootPdf.bytes.subarray(0, 5)), "%PDF-");
  const expectedLength = [...chapters(), ...includes()].reduce((length, file) => length + encode(file.source).length, 0);
  assert.equal(rootPdf.sourceLength, expectedLength);
  const mutableFiles = chapters(), mutableIncludes = includes();
  try {
    assert.equal(session.smartPunctuation, true); assert.equal(session.sourceLength, expectedLength);
    assertSmartHtml(json(session.renderChapterPreview(0)).html, json(session.renderChapterPreview(1)).html);
    const initial = [session.renderPdf(), session.renderEpub(), session.renderSite()];
    for (const output of initial) assertSourcePolicy(output);
    for (const [index, method] of ["renderPdf", "renderEpub", "renderSite"].entries())
      assert.deepEqual(session[method]().bytes, initial[index].bytes, method + " must be deterministic");
    const epub = [...unzip(initial[1].bytes)].filter(([name]) => name.endsWith(".xhtml"))
      .map(([, bytes]) => decode(bytes)).join("\n");
    assert(epub.includes("“it’s done”") && epub.includes("raw--code"));
    const site = unzip(initial[2].bytes);
    assertSmartHtml(decode(site.get("start.html")), decode(site.get("target.html")));
    const search = session.searchIndex(); assertSourcePolicy(search);
    assert(json(search).chapters[0].title.includes("“Start” – …"));
    assert.equal(bookApi.parseBookLinkReport(session.validateLinks().bytes, chapters().map(file => file.path)).summary.findings, 0);
    const verification = session.verifyPdf(); assertSourcePolicy(verification);
    const report = bookApi.parseBookPdfVerificationReport(verification.bytes, chapters().map(file => file.path));
    assert(report.layout.page_count > 0);
    assert(report.destinations.filter(item => item.kind === "link").every(item => item.status === "resolved"));
    const originalInclude = encode(includes()[0].source);
    const includedLink = report.destinations.find(item => item.source.status === "mapped"
      && item.source.ranges.some(range => range.path === "parts/prose.md"
        && decode(originalInclude.subarray(range.start, range.end)) === "../target.md#a-b"));
    assert(includedLink, "PDF link must retain the original included UTF-8 destination range");
    assert(includedLink.destination.endsWith("target.md#ab"));

    session.setSmartPunctuation(false);
    assert.equal(session.smartPunctuation, false); assert.equal(session.sourceRevision, 0);
    assert(json(session.renderChapterPreview(0)).html.includes('href="target.html#a-b">first'));
    assert.equal(Object.hasOwn(session.renderSite(), "smartPunctuation"), false);
    session.setSmartPunctuation(true);
    assert.equal(session.sourceRevision, 0);
    assert.deepEqual(session.renderSite().bytes, initial[2].bytes, "re-enabling policy must reparse original source");

    mutableIncludes[0].source = mutableIncludes[0].source.replace("done", "updated");
    const update = session.updateSources([mutableIncludes[0]], { expectedRevision: 0 });
    assert.equal(update.revision, 1); assert(update.reparsedChapters.includes(0));
    assert.equal(session.smartPunctuation, true);
    assert(json(session.renderChapterPreview(0)).html.includes("“it’s updated”…"));
    const stable = session.renderSite().bytes;
    assert.throws(() => session.updateSources([{ path: "parts/prose.md", source: "{{#include missing.md}}" }]));
    assert.equal(session.sourceRevision, 1); assert.equal(session.smartPunctuation, true);
    assert.deepEqual(session.renderSite().bytes, stable);
    mutableFiles.reverse();
    const replaced = session.replaceSources(mutableFiles, { includeSources: mutableIncludes, expectedRevision: 1 });
    assert.equal(replaced.revision, 2); assert.equal(session.smartPunctuation, true);
    const rebuilt = await bookApi.createBook(mutableFiles, settings(mutableIncludes));
    try {
      for (const method of ["renderPdf", "renderEpub", "renderSite", "searchIndex", "sourceDiagnostics", "verifyPdf"])
        assert.deepEqual(session[method]().bytes, rebuilt[method]().bytes, method + " incremental/fresh parity");
    } finally { rebuilt.dispose(); }
  } finally { session.dispose(); }

  const rootSite = await renderer.renderBookSite(chapters(), {
    smartPunctuation: true, profile: "commonmark-gfm", includeSources: includes(), title: "Pinned--metadata...", toc: false,
  });
  assertSourcePolicy(rootSite);
  const rootArchive = unzip(rootSite.bytes);
  assertSmartHtml(decode(rootArchive.get("start.html")), decode(rootArchive.get("target.html")));
  assert.deepEqual((await renderer.renderBookPdf(chapters(), settings())).bytes, rootPdf.bytes);
  for (const profile of [undefined, "commonmark-gfm", "gfm-plus"]) {
    const raw = engine.FmdBook.newWithSourceOptions(["literal.md"], ['# "Title" -- ...'], profile, true);
    try {
      assert.equal(raw.smartPunctuation, true);
      assert(JSON.parse(decode(raw.renderChapterPreview(0))).html.includes("“Title” – …"));
      raw.setSmartPunctuation(false); assert.equal(raw.smartPunctuation, false);
      const legacy = engine.FmdBook.newWithProfile(["literal.md"], ['# "Title" -- ...'], profile);
      try { assert.deepEqual(raw.renderSite(), legacy.renderSite()); } finally { legacy.free(); }
    } finally { raw.free(); }
  }

  const diagnosticSource = '"café" -- \\"literal\\" &quot;entity&quot;\r\n\r\n```text\r\n"code" -- ...\r\n';
  const diagnosticFiles = [{ path: "diagnostic.md", source: diagnosticSource }];
  const plain = await bookApi.checkBookSourceDiagnostics(diagnosticFiles);
  const smart = await bookApi.checkBookSourceDiagnostics(diagnosticFiles, { smartPunctuation: true });
  assertSourcePolicy(smart); assert.deepEqual(smart.bytes, plain.bytes);
  const finding = json(smart).chapters[0].diagnostics.find(item => item.code === "unclosed_fence");
  assert(finding); assert.equal(finding.start, encode(diagnosticSource.slice(0, diagnosticSource.indexOf("```text"))).length);
  assert.equal(finding.end, encode(diagnosticSource).length);

  const { createBookWorkerClient } = await import(entry(directory, "book_worker.mjs")), stops = [];
  const worker = createBookWorkerClient({ retainBook: true, timeoutMs: 60000, workerFactory: workerFactory(directory, stops) });
  try {
    const output = await worker.render(chapters(), "site", settings()); assertSourcePolicy(output);
    assert.deepEqual(output.bytes, rootSite.bytes, "real worker and root site must share the same source policy");
    const verified = await worker.renderSourceUpdate([], "pdf-verification", { expectedRevision: worker.retainedInputRevision });
    assertSourcePolicy(verified);
    assert.equal(bookApi.parseBookPdfVerificationReport(verified.bytes, chapters().map(file => file.path)).navigation.summary.findings, 0);
    const updated = await worker.renderSourceUpdate([{ path: "parts/prose.md", source: includes()[0].source.replace("done", "worker") }],
      "chapter-preview", { expectedRevision: worker.retainedInputRevision });
    assertSourcePolicy(updated); assert(json(updated).html.includes("“it’s worker”…"));
  } finally { worker.dispose(); await Promise.all(stops); }

  process.stderr.write("PASS real WASM: source-aware book constructors, cold capture, PDF/EPUB/site, included collisions, literal preservation, retained policy transitions, source updates/replacements, diagnostics, search, PDF verification, determinism and packaged worker parity\n");
}

try { if (isMainThread) await main(); else await workerMain(); }
catch (error) {
  process.stderr.write(`FAIL real-WASM book smart punctuation: ${String(error?.stack ?? error)}\n`);
  process.exitCode = 1;
}
