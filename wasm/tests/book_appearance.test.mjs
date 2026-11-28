// Production adapters with an explicit native ABI double. JSON describes calls;
// real rendering is checked independently by the native and generated-WASM tests.
import assert from "node:assert/strict";
import test from "node:test";
import { Worker } from "node:worker_threads";
import { bookAppearanceReceipt, bookLinkOptions, prepareBookInput } from "../book_session.mjs";
import { createCachedBookRenderer } from "../book_retained.mjs";
import { createBookWorkerClient, installBookWorker } from "../book_worker.mjs";
import { createBookPublicationClient } from "../book_publication.mjs";
import { renderBookSelectedPreview } from "../book_site_preview.mjs";
import { nativeFixture } from "./book_worker_delta_fixture.mjs";

const files = [{ path: "one.md", source: "# One\n\nTerm\n: Definition" }];
const decode = result => JSON.parse(new TextDecoder().decode(result.bytes));
const encode = value => new TextEncoder().encode(JSON.stringify(value));
const unsupported = { code: "UNSUPPORTED_BOOK_APPEARANCE" };
function transport(t, alter = value => value, native = {}) {
  const endpoints = [];
  const factory = () => {
    const thread = new Worker(new URL("./book_worker_delta_fixture.mjs", import.meta.url), {
      workerData: { counters: new SharedArrayBuffer(24), ...native },
    });
    const endpoint = new EventTarget(); endpoint.messages = [];
    thread.on("message", value => endpoint.dispatchEvent(new MessageEvent("message", { data: alter(value) })));
    for (const kind of ["error", "messageerror"])
      thread.on(kind, () => endpoint.dispatchEvent(new Event(kind)));
    endpoint.postMessage = (value, transfer) => {
      endpoint.messages.push(structuredClone(value)); thread.postMessage(value, transfer);
    };
    endpoint.terminate = () => thread.terminate(); endpoints.push(endpoint); return endpoint;
  };
  const make = () => createBookWorkerClient({ retainBook: true, workerFactory: factory, timeoutMs: 10000 });
  const client = make(); t.after(() => client.dispose());
  return { client, make, endpoints };
}

test("book appearance presets are canonical, captured once and owned before initialization", async () => {
  let assetReads = 0;
  for (const appearance of [null, "", "sepia", "DARK", " dark ", true, 1, {}]) {
    assert.throws(() => prepareBookInput(files, { appearance,
      get images() { assetReads++; throw Error("appearance must be admitted first"); } }), { code: "INVALID_OPTIONS" });
  }
  assert.equal(assetReads, 0);
  const f = nativeFixture(); let reads = 0;
  const image = new Uint8Array([1, 2, 3]);
  const options = { get appearance() { reads++; return reads === 1 ? "charcoal" : "high-contrast-light"; },
    font: "serif", darkMode: "disabled", fontScale: 1.3, page: { size: "letter" },
    images: [{ destination: "one.png", bytes: image }] };
  const pending = f.engine.createBook(files, options);
  image.fill(9);
  const session = await pending;
  try {
    for (const output of [session.renderPdf(), session.renderEpub(), session.renderSite()]) {
      assert.equal(output.appearance, "charcoal");
      assert.equal(decode(output).settings.appearance, "charcoal");
      assert.deepEqual(decode(output).settings.theme, ["serif", "disabled"]);
      assert.equal(decode(output).settings.fontScale, 1.3);
      assert.equal(decode(output).images[0].sha256,
        "039058c6f2c0cb492c533b0a4d14ef77cc0f78abccced5287d84a1a2011cfb81");
    }
    assert.equal(reads, 1); assert.equal(f.stats.creates, 1);
    assert.equal(session.renderPdf({ page: { size: "letter" } }).appearance, "charcoal");
  } finally { session.dispose(); }
});

test("explicit appearances refuse old native books before construction while defaults remain compatible", async () => {
  const f = nativeFixture({ oldAppearance: true });
  for (const appearance of ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"])
    await assert.rejects(f.engine.createBook(files, { appearance }), unsupported);
  assert.equal(f.stats.creates, 0);
  const output = await f.engine.renderBookSite(files);
  assert(!Object.hasOwn(output, "appearance")); assert.equal(decode(output).settings.appearance, undefined);
  assert.equal(f.stats.creates, 1); assert.equal(f.stats.frees, 1);
  const current = nativeFixture();
  for (const appearance of ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"]) {
    const rendered = await current.engine.renderBookPdf(files, { appearance });
    assert.equal(rendered.appearance, appearance);
    assert.equal(decode(rendered).settings.appearance, appearance);
  }
  const failed = nativeFixture({ appearanceFailure: true });
  await assert.rejects(failed.engine.createBook(files, { appearance: "dark" }), { code: "FIXTURE_APPEARANCE" });
  assert.equal(failed.stats.creates, 1); assert.equal(failed.stats.frees, 1);
});

test("retained native books and output caches cannot reuse a different appearance palette", async () => {
  const f = nativeFixture();
  const cached = createCachedBookRenderer(f.retained, api => api.renderBookSite());
  const render = async (source, appearance, format = "site") => {
    const input = prepareBookInput([{ ...files[0], source }], { appearance });
    return cached.render(input.files, input.options, format);
  };
  try {
    const first = await render(files[0].source, "charcoal");
    const hit = await render(files[0].source, "charcoal");
    assert.deepEqual(hit, first); assert.notEqual(hit.bytes, first.bytes);
    assert.equal(cached.cacheStats.hits, 1); assert.equal(f.stats.exports, 1);
    const edited = await render("Changed term\n: Changed definition", "charcoal", "pdf");
    assert.equal(edited.appearance, "charcoal"); assert.equal(f.stats.updates, 1);
    assert.equal(f.stats.creates, 1);
    const changed = await render("Changed term\n: Changed definition", "high-contrast-light", "epub");
    assert.equal(changed.appearance, "high-contrast-light"); assert.equal(decode(changed).settings.appearance, "high-contrast-light");
    assert.equal(f.stats.creates, 2);
    const ordinary = await render("Changed term\n: Changed definition", undefined);
    assert(!Object.hasOwn(ordinary, "appearance")); assert.equal(f.stats.creates, 3);
    const automatic = await render("Changed term\n: Changed definition", "auto");
    assert.equal(automatic.appearance, "auto"); assert.equal(f.stats.creates, 4);
  } finally { cached.clear(); }
});

test("real worker source deltas preserve the palette and resources across every rendered format", async t => {
  const f = transport(t), bytes = new Uint8Array([4, 5, 6]);
  const options = { appearance: "charcoal", images: [{ destination: "one.png", bytes }] };
  const pending = f.client.render(files, "pdf", options);
  options.appearance = "high-contrast-light"; bytes.fill(9);
  const first = await pending;
  assert.equal(first.appearance, "charcoal");
  const images = decode(first).images;
  for (const format of ["epub", "site", "preview", "pdf"]) {
    const result = await f.client.renderSourceUpdate([{ path: "one.md", source: `${format}\n: Definition` }],
      format, { expectedRevision: f.client.retainedInputRevision });
    assert.equal(result.appearance, "charcoal");
    assert.equal(decode(result).settings.appearance, "charcoal");
    assert.deepEqual(decode(result).images, images);
  }
  assert.equal(f.endpoints.length, 1);
  assert(f.endpoints[0].messages.slice(1).every(message => !Object.hasOwn(message, "options")));
});

for (const field of ["bookAppearance", "appearance"]) {
  for (const delta of [false, true]) test(`worker ${field} acknowledgements cannot disappear on ${delta ? "source deltas" : "initial exports"}`, async t => {
    const f = transport(t, value => {
      if (!delta || value.id > 1) delete value[field];
      return value;
    });
    if (delta) {
      await f.client.render(files, "site", { appearance: "high-contrast-light" });
      await assert.rejects(f.client.renderSourceUpdate([], "epub", { expectedRevision: f.client.retainedInputRevision }), unsupported);
    } else await assert.rejects(f.client.render(files, "site", { appearance: "high-contrast-light" }), unsupported);
    assert.equal(f.client.retainedInputRevision, null); assert.equal(f.client.busy, false);
  });
}

test("old native appearance capability errors survive real worker transport", async t => {
  const f = transport(t, value => value, { oldAppearance: true });
  await assert.rejects(f.client.render(files, "pdf", { appearance: "charcoal" }), unsupported);
  assert(!Object.hasOwn(await f.client.render(files, "site"), "appearance"));
});

test("source-only retained checks acknowledge private capture without claiming a rendered palette", async () => {
  const sourceOnly = bookLinkOptions({ get appearance() { throw Error("source-only checks must not read appearance"); } });
  assert(!Object.hasOwn(prepareBookInput(files, sourceOnly).options, "appearance"));
  let listener; const replies = [];
  installBookWorker({ addEventListener(_, handle) { listener = handle; }, postMessage(value) { replies.push(value); } }, {
    async renderRetainedBook(_files, options, format) {
      assert.equal(options.appearance, "charcoal");
      return { bytes: encode({ kind: format }), sourceLength: 10,
        ...(format === "links" ? {} : { appearance: options.appearance }) };
    }, clearRetainedBook() {},
  });
  const base = { schemaVersion: 1, retainBook: true, maxOutputBytes: 1024 };
  await listener({ data: { ...base, id: 1, format: "site", files, options: { appearance: "charcoal" } } });
  await listener({ data: { ...base, id: 2, format: "links", sourceUpdate: { expectedRevision: 1, files: [] } } });
  assert.equal(replies[1].error, undefined);
  assert.equal(replies[1].bookAppearance, "charcoal");
  assert(!Object.hasOwn(replies[1], "appearance"));
});

test("atomic publication retains one appearance through PDF, EPUB and site outputs", async t => {
  const f = transport(t);
  const publication = createBookPublicationClient({ createClient: f.make, captureInput: prepareBookInput });
  t.after(() => publication.dispose());
  const result = await publication.render(files, ["pdf", "epub", "site"], { appearance: "charcoal" });
  assert.equal(result.outputs.length, 3);
  for (const output of result.outputs) {
    assert.equal(output.appearance, "charcoal");
    assert.equal(decode(output).settings.appearance, "charcoal");
  }
  const refusing = createBookPublicationClient({ captureInput: prepareBookInput, createClient() {
    const client = f.make();
    return { ...client, async renderSourceUpdate(...args) {
      const { appearance, ...unacknowledged } = await client.renderSourceUpdate(...args);
      assert.equal(appearance, "high-contrast-light"); return unacknowledged;
    } };
  } });
  t.after(() => refusing.dispose());
  await assert.rejects(refusing.render(files, ["pdf", "epub"], { appearance: "high-contrast-light" }), unsupported);
});

test("selected preview captures and checks the native chapter palette before async initialization", async () => {
  let release, disposed = false;
  const wait = new Promise(resolve => { release = resolve; });
  const bytes = encode({ schema: "fmd-book-chapter-preview-v1", selected: 0,
    pages: [{ path: "one.html", source: "one.md", title: "One" }], html: "<p>Native fixture output</p>" });
  const engine = { async createBook() {
    await wait;
    return { chapterCount: 1, supportsChapterPreview: true,
      renderChapterPreview: () => ({ bytes, sourceLength: 10, appearance: "charcoal" }),
      dispose() { disposed = true; } };
  } };
  const options = { appearance: "charcoal" }, pending = renderBookSelectedPreview(engine, files, options);
  options.appearance = "high-contrast-light"; release();
  assert.equal((await pending).appearance, "charcoal"); assert(disposed);
  await assert.rejects(renderBookSelectedPreview(engine, files, { appearance: "high-contrast-light" }), unsupported);
});

test("appearance receipts validate omission, canonical shape, exact identity and data fields", () => {
  assert.deepEqual(bookAppearanceReceipt({}), {});
  assert.deepEqual(bookAppearanceReceipt({ appearance: "high-contrast-light" }), { appearance: "high-contrast-light" });
  for (const [output, expected] of [[{}, "high-contrast-light"], [{ appearance: "high-contrast-light" }, undefined],
    [{ appearance: "charcoal" }, "high-contrast-light"], [{ appearance: null }, undefined], [{ appearance: "" }, undefined]])
    assert.throws(() => bookAppearanceReceipt(output, expected), unsupported);
  let reads = 0;
  const getter = { get appearance() { reads++; return "dark"; } };
  assert.throws(() => bookAppearanceReceipt(getter), unsupported);
  assert.throws(() => bookAppearanceReceipt(getter, "dark"), unsupported);
  assert.equal(reads, 0);
});
