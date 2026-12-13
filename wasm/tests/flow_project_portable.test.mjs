import assert from "node:assert/strict";
import { File } from "node:buffer";
import test from "node:test";
import { flowPortableProjectDownload, readPortableFlowProjectFile, consumePortableFlowProject,
  discardPortableFlowProject, FLOW_PORTABLE_PROJECT_LIMIT } from "../demo/flow_portable_project.mjs";
import { createLocalImageSources, createDirectoryImageSources, rebaseDirectoryImageSources,
  snapshotLocalImageSources, validateStoredImageMetadata, createStoredImageSources } from "../demo/local_image_sources.mjs";
import { createFlowImageState, getFlowImageState } from "../demo/flow_image_state.mjs";
import { parseFlowProject } from "../demo/flow_project.mjs";
import { normalizeRenderSettings } from "../demo/flow_render_settings.mjs";

const source = Object.freeze({ filename: "café.md", source: "\ufeff# Café\r\n\n![a](caf%C3%A9%20image.png)\r" });
const settings = Object.freeze({ profile: "commonmark-gfm", appearance: "high-contrast-dark", title: "Exact\r\nTitle", font: "serif", fontEmbedding: "full", htmlFontFormat: "ttf",
  pageSize: "a5", footerCenter: "{page} / {pages}", pdfPolicy: "2b" });
const png = new Uint8Array(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j2ioAAAAASUVORK5CYII=", "base64"));
const gif = new Uint8Array(Buffer.from("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7", "base64"));
const svg = new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>');
const context = () => ({ signal: new AbortController().signal, maxBytes: 8 * 1024 * 1024 });
const grant = (files = [], embedded = false) => ({ sources: createLocalImageSources(files), embedded });
const file = text => new File([text], "portable.fmdflow.bundle.json");
const folderFile = (bytes, path) => {
  const value = new File([bytes], path.split("/").at(-1));
  Object.defineProperty(value, "webkitRelativePath", { value: path });
  return value;
};
async function envelope(files = [new File([Uint8Array.of(1)], "one.png")]) {
  return JSON.parse(await (await flowPortableProjectDownload(source, settings, grant(files))).blob.text());
}
async function restore(value) {
  const review = await readPortableFlowProjectFile(value);
  return { review, ...consumePortableFlowProject(review, { authorizeImages: true }) };
}

test("portable projects preserve exact source/settings and every selected original, including unused images", async () => {
  const originals = [["café image.png", png], ["unused.gif", gif], ["literal%20.svg", svg]];
  const output = await flowPortableProjectDownload(source, settings,
    grant(originals.map(([name, bytes]) => new File([bytes], name)), true));
  assert.equal(output.filename, "café.fmdflow.bundle.json");
  assert.equal(output.imageCount, 3);
  assert.equal(output.imageBytes, png.length + gif.length + svg.length);
  const raw = JSON.parse(await output.blob.text());
  assert.deepEqual(parseFlowProject(JSON.stringify(raw.project)).document, source);
  const restored = await restore(new File([output.blob], output.filename));
  assert.deepEqual(restored.review.document, source);
  assert.deepEqual(restored.review.settings, normalizeRenderSettings(settings).values);
  assert.equal(restored.review.settings.appearance, "high-contrast-dark");
  for (const format of ["html", "pdf", "epub", "svg"])
    assert.equal(normalizeRenderSettings(restored.review.settings)[format].appearance, "high-contrast-dark");
  assert.equal(restored.embedded, true);
  assert.deepEqual(restored.review.resources.paths, originals.map(([name]) => name));
  for (const [name, bytes] of originals) assert.deepEqual(await restored.sources.load({ url: name }, context()), bytes);
  assert.deepEqual(await restored.sources.load({ url: "caf%C3%A9%20image.png" }, context()), png);
  assert.deepEqual(await restored.sources.load({ url: "literal%2520.svg" }, context()), svg);
  for (const url of ["https://example.invalid/unused.gif", "/unused.gif", "../unused.gif", "file:///unused.gif"])
    assert.equal(await restored.sources.load({ url }, context()), null);
  const again = await flowPortableProjectDownload(restored.review.document, restored.review.settings, restored);
  assert.equal(await again.blob.text(), await output.blob.text());
});
test("portable projects preserve selected smart punctuation and omit its default", async () => {
  const text = async settings => (await flowPortableProjectDownload(source, settings, grant())).blob.text();
  const legacy = await text({});
  assert.equal(await text({ smartPunctuation: false }), legacy);
  assert.equal(Object.hasOwn(JSON.parse(legacy).project.settings, "smartPunctuation"), false);
  const selected = await text({ smartPunctuation: true });
  const reopened = await restore(file(selected));
  assert.deepEqual(reopened.review.document, source);
  assert.equal(reopened.review.settings.smartPunctuation, true);
  assert.equal(normalizeRenderSettings(reopened.review.settings).preview.smartPunctuation, true);
  const again = await flowPortableProjectDownload(reopened.review.document, reopened.review.settings, reopened);
  assert.equal(await again.blob.text(), selected);
});

test("directory projects keep relative paths, exact base and resolver containment without original pickers", async () => {
  const sources = createDirectoryImageSources([
    folderFile(png, "selected/images/café.png"),
    folderFile(gif, "selected/docs/extra.gif"),
    folderFile(new TextEncoder().encode("unselected source"), "selected/docs/guide.md"),
  ], { documentPath: "docs/guide.md" });
  const output = await flowPortableProjectDownload(source, {}, { sources, embedded: false });
  const raw = JSON.parse(await output.blob.text());
  assert.equal(raw.images.rootName, "selected");
  assert.equal(raw.images.documentPath, "docs/guide.md");
  assert.deepEqual(raw.images.files.map(x => x.path), ["docs/extra.gif", "images/café.png"]);
  const restored = await restore(new File([output.blob], output.filename));
  assert.equal(restored.sources.documentPath, "docs/guide.md");
  assert.deepEqual(await restored.sources.load({ url: "../images/caf%C3%A9.png" }, context()), png);
  assert.deepEqual(await restored.sources.load({ url: "./extra.gif" }, context()), gif);
  assert.deepEqual(restored.sources.references, sources.references);
  for (const url of ["../../images/café.png", "%2e%2e/images/café.png", "../images%2fcafé.png", "/selected/images/café.png"])
    assert.equal(await restored.sources.load({ url }, context()), null);
  const rebased = rebaseDirectoryImageSources(restored.sources, "next.md");
  assert.deepEqual(await rebased.load({ url: "images/caf%C3%A9.png" }, context()), png);
  assert.equal(await restored.sources.load({ url: "images/café.png" }, context()), null);
});

test("resource reviews require the existing explicit acceptance and can be consumed only once", async () => {
  const raw = await envelope(), review = await readPortableFlowProjectFile(file(JSON.stringify(raw)));
  assert(Object.isFrozen(review) && Object.isFrozen(review.resources) && Object.isFrozen(review.resources.paths));
  assert.equal(review.resources.imageCount, 1);
  assert.equal(Object.hasOwn(review.resources, "sources"), false);
  assert.throws(() => consumePortableFlowProject(review), { code: "RESOURCE_AUTHORIZATION_REQUIRED" });
  const accepted = consumePortableFlowProject(review, { authorizeImages: true });
  assert.equal(accepted.sources.count, 1);
  assert.throws(() => consumePortableFlowProject(review, { authorizeImages: true }), { code: "INVALID_PROJECT" });
  const declined = await readPortableFlowProjectFile(file(JSON.stringify(raw)));
  discardPortableFlowProject(declined);
  assert.throws(() => consumePortableFlowProject(declined, { authorizeImages: true }), { code: "INVALID_PROJECT" });
});

test("source-only envelope compatibility stays strict and portable input rejects unknown authority fields", async () => {
  const raw = await envelope();
  assert.throws(() => parseFlowProject(JSON.stringify(raw)), { code: "INVALID_PROJECT" });
  for (const mutate of [
    value => { value.schemaVersion = 2; },
    value => { value.images.files[0].url = "https://example.invalid/x"; },
    value => { value.project.images = []; },
    value => { value.embeddedImages = "true"; },
    value => { value.workerUrl = "/worker.js"; },
  ]) {
    const next = structuredClone(raw); mutate(next);
    await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(next))));
  }
});

test("canonical base64 checks reject padding, alphabet and declared-size mismatches", async () => {
  const raw = await envelope();
  for (const [data, size] of [["AB==", 1], ["AQ=A", 1], ["AQ==\n", 1], ["AR==", 1],
    ["AQ-_", 3], ["AQ==", 2], ["AQI=", 3], ["AQJ=", 2]]) {
    const next = structuredClone(raw); Object.assign(next.images.files[0], { data, size });
    await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(next))), { code: "INVALID_PROJECT" });
  }
  for (const bytes of [Uint8Array.of(0), Uint8Array.of(1, 2), Uint8Array.of(3, 4, 5),
    Uint8Array.from({ length: 24581 }, (_, index) => index % 256)]) {
    const output = await flowPortableProjectDownload(source, {}, grant([new File([bytes], "x.png")]));
    const result = await restore(new File([output.blob], output.filename));
    assert.deepEqual(await result.sources.load({ url: "x.png" }, context()), bytes);
  }
});

test("image metadata rejects traversal, ambiguous flat aliases and size budgets before decoding", async () => {
  const raw = await envelope();
  for (const path of ["../one.png", "/one.png", "a\\one.png", "C:/one.png", "\ud800.png"]) {
    const next = structuredClone(raw); next.images.files[0].path = path;
    await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(next))), { code: "INVALID_LOCAL_IMAGES" });
  }
  for (const size of [0, -1, 8 * 1024 * 1024 + 1, 1.5]) {
    const next = structuredClone(raw); next.images.files[0].size = size;
    await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(next))), { code: "INVALID_LOCAL_IMAGES" });
  }
  const collision = structuredClone(raw);
  collision.images.files = ["a b.png", "a%20b.png"].map(path => ({ ...raw.images.files[0], path }));
  await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(collision))), { code: "INVALID_LOCAL_IMAGES" });
  const excess = structuredClone(raw);
  excess.images.files = Array.from({ length: 5 }, (_, i) => ({
    ...raw.images.files[0], path: i + ".png", size: 8 * 1024 * 1024, data: "invalid",
  }));
  await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(excess))), { code: "INVALID_LOCAL_IMAGES" });
  const many = structuredClone(raw);
  many.images.files = Array.from({ length: 129 }, (_, i) => ({ ...raw.images.files[0], path: i + ".png" }));
  await assert.rejects(readPortableFlowProjectFile(file(JSON.stringify(many))), { code: "INVALID_PROJECT" });
});

test("metadata and payload admission read no getters or inherited authority", () => {
  let reads = 0;
  const base = { kind: "files", rootName: "", documentPath: "", files: [{ path: "x.png", size: 1 }] };
  for (const next of [
    Object.create(base), { ...base, get unknown() { reads++; return 1; } },
    { ...base, files: [{ path: "x.png", get size() { reads++; return 1; } }] },
  ]) assert.throws(() => validateStoredImageMetadata(next), { code: "INVALID_LOCAL_IMAGES" });
  const metadata = validateStoredImageMetadata(base);
  const payloads = [];
  Object.defineProperty(payloads, "0", { get() { reads++; return Uint8Array.of(1); } });
  assert.throws(() => createStoredImageSources(metadata, payloads), { code: "INVALID_LOCAL_IMAGES" });
  assert.throws(() => createStoredImageSources(metadata, [new Uint8Array(new SharedArrayBuffer(1))]),
    { code: "INVALID_LOCAL_IMAGES" });
  assert.equal(reads, 0);
});

test("only captured picker grants can be saved; arbitrary host resolvers cannot be archived", async () => {
  let calls = 0;
  const foreign = { count: 1, references: ["![x](https://example.invalid/x)"], load() { calls++; } };
  await assert.rejects(flowPortableProjectDownload(source, {}, { sources: foreign, embedded: true }),
    { code: "INVALID_LOCAL_IMAGES" });
  assert.equal(calls, 0);
  const selected = createLocalImageSources([new File([png], "x.png")]);
  await assert.rejects(flowPortableProjectDownload(source, {}, { sources: { ...selected }, embedded: true }),
    { code: "INVALID_LOCAL_IMAGES" });
});

test("selected-file snapshots own exact bytes and reject changed read lengths", async () => {
  const original = Uint8Array.of(1, 2, 3), selected = new File([original], "x.png");
  selected.arrayBuffer = async () => original.buffer;
  const capture = snapshotLocalImageSources(createLocalImageSources([selected]));
  const owned = await capture.read(0); original[0] = 9;
  assert.deepEqual(owned, Uint8Array.of(1, 2, 3));
  selected.arrayBuffer = async () => new ArrayBuffer(2);
  await assert.rejects(capture.read(0), { code: "INVALID_LOCAL_IMAGES" });
});

test("input byte budgets and UTF-8 checks fail without a resource grant", async () => {
  let reads = 0;
  const oversized = { [Symbol.toStringTag]: "File", size: FLOW_PORTABLE_PROJECT_LIMIT + 1,
    arrayBuffer() { reads++; } };
  await assert.rejects(readPortableFlowProjectFile(oversized), { code: "INVALID_FILE" });
  assert.equal(reads, 0);
  await assert.rejects(readPortableFlowProjectFile(new File([Uint8Array.of(255)], "bad.json")), { code: "INVALID_UNICODE" });
  await assert.rejects(readPortableFlowProjectFile({ [Symbol.toStringTag]: "File", size: 2,
    arrayBuffer: async () => new ArrayBuffer(1) }), { code: "INVALID_FILE" });
  const raw = await envelope();
  assert.equal((await restore(file("\ufeff" + JSON.stringify(raw)))).sources.count, 1);
});

test("source/grant snapshots and cancellation are checked after physical selected-file reads", async () => {
  const image = new File([png], "x.png");
  let release, reads = 0, current = true;
  image.arrayBuffer = async () => { reads++; await new Promise(resolve => { release = resolve; }); return png.slice().buffer; };
  const work = flowPortableProjectDownload(source, {}, grant([image]), {
    check() { if (!current) throw Object.assign(new Error("changed"), { code: "STALE_PROJECT" }); },
  });
  assert.equal(reads, 1);
  current = false; release();
  await assert.rejects(work, { code: "STALE_PROJECT" });
  const abort = new AbortController();
  const cancelled = flowPortableProjectDownload(source, {}, grant([image]), { signal: abort.signal });
  abort.abort(); release();
  await assert.rejects(cancelled, { name: "AbortError" });
});

test("shared image revisions reject stale grants and revocation survives subscription failures", () => {
  const state = createFlowImageState(), initial = state.current;
  let observed = 0;
  state.subscribe(() => { throw new Error("preview unavailable"); });
  state.subscribe(() => { observed++; });
  const selected = createLocalImageSources([new File([png], "x.png")]);
  const captured = state.replace(selected, { embedded: false, expected: initial });
  assert.equal(captured.embedded, false);
  assert.equal(state.replace(selected, { embedded: false }), captured);
  assert.throws(() => state.replace(selected, { embedded: true, expected: initial }), { code: "STALE_PROJECT" });
  state.revoke();
  assert.equal(state.current.sources.count, 0);
  assert.equal(state.current.embedded, false);
  state.clearSelected();
  assert.equal(state.current.embedded, false);
  assert.equal(observed, 2);
  const editor = {};
  assert.equal(getFlowImageState(editor), getFlowImageState(editor));
  assert.notEqual(getFlowImageState({}), getFlowImageState(editor));
});
