// Real workbench model, draft controls, project codecs and capture ownership.
// DOM and worker endpoints are explicit adapters; no rendered-fidelity claim.
import assert from "node:assert/strict";
import test from "node:test";
import { File } from "node:buffer";
import {
  BOOK_SOURCE_PROJECT_VERSION, createBookCollection, normalizeBookProject,
  normalizeBookPublication, readBookProject, readPortableBookProject,
  discardPortableBookProject, serializeBookProject,
} from "../demo/book_collection.mjs";
import { createBookCollectionCapture } from "../book_worker.mjs";
import { createBookPdfProof } from "../book_pdf_proof.mjs";
import { collection, setup } from "./book_publication_archival_helpers.mjs";

test("smart punctuation stages and applies once without editing sources or resource grants", t => {
  const h = setup(t, { profile: "commonmark-gfm", appearance: "charcoal", baselineGridPt: 13 });
  const before = h.book.snapshot(), revision = h.book.revision, events = [];
  const configuration = h.book.renderConfigurationRevision, resource = h.book.renderResourceRevision;
  h.book.subscribe(() => events.push(h.book.project()));
  const checkbox = h.el("smartPunctuation");
  assert.equal(checkbox.type, "checkbox"); assert.equal(checkbox.checked, false);
  assert.equal(checkbox.parentElement.tagName, "label");
  assert.match(checkbox.parentElement.children.at(-1).textContent, /Smart punctuation/);
  assert.match(checkbox.getAttribute("aria-describedby"), /punctuation-help/);
  h.input("smartPunctuation", true);
  assert.deepEqual(h.book.snapshot(), before); assert.equal(h.book.revision, revision);
  assert.match(h.el("status").textContent, /Unapplied/);
  h.ui.apply();
  assert.equal(h.book.options.smartPunctuation, true);
  assert.equal(h.book.revision, revision + 1);
  assert.equal(h.book.renderConfigurationRevision, configuration + 1);
  assert.equal(h.book.renderResourceRevision, resource + 1);
  assert.equal(events.length, 1); assert.equal(events[0].schemaVersion, 9);
  assert.equal(JSON.parse(h.el("current").textContent).smartPunctuation, true);
  const after = h.book.snapshot(); assert.deepEqual(after.files, before.files);
  for (const key of ["profile", "appearance", "baselineGridPt", "page", "title", "author", "lang", "images", "fontAssets", "includeSources"])
    assert.deepEqual(after.options[key], before.options[key]);
  h.ui.apply(); assert.equal(h.book.revision, revision + 1);
  h.input("baseFontSize", "12"); h.ui.apply();
  assert.equal(h.book.options.smartPunctuation, true, "unrelated profile edits retain the policy");
  assert.equal(h.captures, 0, "typography controls never flush or rewrite source text");
});

test("only enabled punctuation needs schema9 and false restores each older minimum", t => {
  const book = createBookCollection(); t.after(() => book.dispose());
  assert.equal(BOOK_SOURCE_PROJECT_VERSION, 9);
  for (const value of [{}, { smartPunctuation: undefined }, { smartPunctuation: false }]) {
    book.setPublication(value, book.revision);
    assert.equal(book.revision, 0); assert.equal(book.project().schemaVersion, 1);
    assert.deepEqual(normalizeBookPublication(value), {});
    assert.equal(Object.hasOwn(book.options, "smartPunctuation"), false);
  }
  for (const [value, schema] of [[{ appearance: "auto" }, 8], [{ profile: "gfm-plus" }, 7],
    [{ baselineGridPt: 13 }, 6], [{ pdfA: "2b" }, 5], [{ baseFontSize: 12 }, 4], [{}, 1]]) {
    book.setPublication({ ...value, smartPunctuation: true }, book.revision);
    assert.equal(book.project().schemaVersion, 9);
    book.setPublication({ ...value, smartPunctuation: false }, book.revision);
    assert.equal(book.project().schemaVersion, schema);
    assert.equal(Object.hasOwn(book.options, "smartPunctuation"), false);
  }
  book.append({ chapters: [{ path: "one.md", source: "# One--two" }], images: [],
    includeSources: [{ path: "part.md", source: "Quoted..." }] });
  book.setPublication({ smartPunctuation: true }, book.revision);
  book.setPublication({ smartPunctuation: false }, book.revision);
  assert.equal(book.project().schemaVersion, 2);
  book.setPage({ size: "a4" }, book.revision);
  book.setPublication({ smartPunctuation: true }, book.revision);
  book.setPublication({}, book.revision); assert.equal(book.project().schemaVersion, 3);
});

test("saved and portable smart books roundtrip exact sources with separate resource approval", async t => {
  const book = collection(t);
  book.setPublication({ smartPunctuation: true, profile: "commonmark-gfm", appearance: "charcoal" }, book.revision);
  const source = book.projectDownload();
  const parsed = await readBookProject(new File([source.blob], source.filename));
  assert.equal(parsed.schemaVersion, 9); assert.equal(parsed.options.smartPunctuation, true);
  assert.deepEqual(parsed.files, book.project().files);
  const restored = createBookCollection(); t.after(() => restored.dispose());
  restored.replaceProject(parsed);
  assert.equal(serializeBookProject(restored.project()), serializeBookProject(book.project()));
  assert.deepEqual(restored.images, []); assert.deepEqual(restored.fonts, []);
  const bundle = await book.portableDownload();
  const review = await readPortableBookProject(new File([bundle.blob], bundle.filename));
  t.after(() => discardPortableBookProject(review));
  const before = restored.snapshot();
  assert.throws(() => restored.replacePortableProject(review, restored.revision),
    { code: "RESOURCE_AUTHORIZATION_REQUIRED" });
  assert.deepEqual(restored.snapshot(), before);
  restored.replacePortableProject(review, restored.revision, { authorizeResources: true });
  assert.deepEqual(restored.snapshot(), book.snapshot());
});

test("invalid booleans and accessors reject the entire settings transaction", t => {
  const book = collection(t);
  book.setPublication({ smartPunctuation: true, baseFontSize: 12 }, book.revision);
  const before = book.project(), revision = book.revision;
  for (const smartPunctuation of [null, 0, 1, "true", "false", "", {}, []]) {
    assert.throws(() => book.setPublication({ smartPunctuation, baseFontSize: 16 }, revision),
      { code: "INVALID_OPTIONS" });
    assert.deepEqual(book.project(), before); assert.equal(book.revision, revision);
    assert.throws(() => normalizeBookProject({ ...before, options: { smartPunctuation } }),
      { code: "INVALID_OPTIONS" });
  }
  let reads = 0;
  const options = { get smartPunctuation() { reads++; return true; } };
  assert.throws(() => normalizeBookPublication(options), { code: "INVALID_OPTIONS" });
  for (const schemaVersion of [1, 9])
    assert.throws(() => normalizeBookProject({ schemaVersion, files: [], options }), { code: "INVALID_OPTIONS" });
  assert.equal(reads, 0);
});

test("older schemas refuse enabled intent before portable resource decoding", async t => {
  for (let schemaVersion = 1; schemaVersion < 9; schemaVersion++) {
    assert.throws(() => normalizeBookProject({ schemaVersion, files: [], options: { smartPunctuation: true } }),
      { code: "INVALID_PROJECT", message: /schema version 9/ });
    for (const smartPunctuation of [false, undefined]) {
      const admitted = normalizeBookProject({ schemaVersion, files: [], options: { smartPunctuation } });
      assert.equal(Object.hasOwn(admitted.options, "smartPunctuation"), false);
    }
  }
  assert.throws(() => normalizeBookProject({ schemaVersion: 10, files: [] }), { code: "INVALID_PROJECT" });
  const book = collection(t); book.setPublication({ smartPunctuation: true }, book.revision);
  const output = await book.portableDownload(), raw = JSON.parse(await output.blob.text());
  raw.project.schemaVersion = 8; raw.images[0].data = "not base64";
  await assert.rejects(readPortableBookProject(new File([JSON.stringify(raw)], "invalid.bundle.json")),
    { code: "INVALID_PROJECT", message: /schema version 9/ });
});

test("discard, disable and native defaults preserve the applied policy until Apply", t => {
  const h = setup(t, { smartPunctuation: true, appearance: "auto", profile: "gfm-plus", baseFontSize: 12 });
  const before = h.book.snapshot();
  assert.equal(h.el("smartPunctuation").checked, true);
  h.input("smartPunctuation", false); h.ui.discard();
  assert.equal(h.el("smartPunctuation").checked, true); assert.deepEqual(h.book.snapshot(), before);
  h.input("smartPunctuation", false); h.ui.apply();
  assert.equal(Object.hasOwn(h.book.options, "smartPunctuation"), false);
  assert.equal(h.book.options.appearance, "auto"); assert.equal(h.book.project().schemaVersion, 8);
  h.input("smartPunctuation", true); h.ui.apply();
  const revision = h.book.revision;
  h.ui.defaults(); assert.equal(h.el("smartPunctuation").checked, false);
  assert.equal(h.book.revision, revision); assert.equal(h.book.options.smartPunctuation, true);
  h.ui.apply(); assert.equal(Object.hasOwn(h.book.options, "smartPunctuation"), false);
  assert.equal(h.book.project().schemaVersion, 3);
  assert.deepEqual(h.book.snapshot().files, before.files);
  for (const key of ["page", "title", "images", "fontAssets", "includeSources"])
    assert.deepEqual(h.book.snapshot().options[key], before.options[key]);
});

test("busy, stale and suspended drafts cannot replace a newer punctuation policy", t => {
  const h = setup(t);
  h.input("smartPunctuation", true, null); h.busy(true);
  assert.throws(() => h.ui.apply(), { code: "BOOK_BUSY" }); h.busy(false);
  h.book.setPage({ size: "letter" }, h.book.revision);
  assert.equal(h.el("smartPunctuation").checked, true); assert.equal(h.el("apply").disabled, true);
  assert.throws(() => h.ui.apply(), { code: "STALE_SOURCE" });
  assert.equal(h.book.options.smartPunctuation, undefined);
  h.ui.discard(); h.input("smartPunctuation", true); h.ui.suspend(); h.ui.resume();
  assert.equal(h.el("smartPunctuation").checked, false);
  const saved = h.book.project(); saved.schemaVersion = 9; saved.options.smartPunctuation = true;
  h.book.replaceProject(saved); assert.equal(h.el("smartPunctuation").checked, true);
  h.input("smartPunctuation", false); h.book.replaceProject(saved);
  assert.equal(h.el("smartPunctuation").checked, false); assert.equal(h.el("apply").disabled, true);
  h.ui.discard(); assert.equal(h.el("smartPunctuation").checked, true);
});

test("publication captures retain applied punctuation and reject superseded captures", async t => {
  const h = setup(t), calls = [];
  const worker = { async render(files, format, options) { calls.push({ files, format, options }); return {}; } };
  const capture = createBookCollectionCapture(h.book, worker);
  h.input("smartPunctuation", true); h.ui.apply();
  for (const format of ["preview", "chapter-preview", "pdf", "epub", "site", "pdf-verification"])
    await capture().render(format);
  assert.equal(calls.length, 6);
  for (const call of calls) {
    assert.equal(call.options.smartPunctuation, true);
    assert.deepEqual(call.files, h.book.snapshot().files);
    for (const key of ["images", "fontAssets", "includeSources", "page"])
      assert.deepEqual(call.options[key], h.book.snapshot().options[key]);
  }
  const previous = capture();
  h.input("smartPunctuation", false); h.ui.apply();
  await assert.rejects(previous.render("pdf"), { code: "STALE_SOURCE" });
  await capture().render("pdf");
  assert.equal(Object.hasOwn(calls.at(-1).options, "smartPunctuation"), false);
});

test("only applied punctuation changes retire current PDF proofs", async t => {
  const h = setup(t, { smartPunctuation: true }), seen = [];
  const proof = createBookPdfProof({ collection: h.book, controls: h.controls, worker: {
    async render(_files, _format, options) {
      seen.push(options.smartPunctuation);
      return { format: "book-pdf", mimeType: "application/pdf", extension: "pdf", sourceLength: 1,
        bytes: new TextEncoder().encode("%PDF-1.7\nfixture"),
        ...(options.smartPunctuation ? { smartPunctuation: true } : {}) };
    },
    dispose() {},
  } });
  t.after(() => proof.dispose());
  const first = await proof.render();
  h.input("smartPunctuation", false); assert.equal(proof.current, first);
  h.ui.apply(); assert.equal(proof.current, null);
  await proof.render(); assert.deepEqual(seen, [true, undefined]);
});
