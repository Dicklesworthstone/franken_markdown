// Production workbench controls, collection, codecs and capture/proof ownership.
// DOM, editor and publication-worker boundaries are explicit test adapters;
// PDF envelope fixtures do not claim native rendering or visual fidelity.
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

const presets = ["auto", "light", "dark", "charcoal", "high-contrast-light", "high-contrast-dark"];

for (const appearance of presets) {
  test(appearance + " stages and applies once without changing source or resource grants", t => {
    const h = setup(t, { profile: "commonmark-gfm", baselineGridPt: 13, pdfA: "2b", pdfAStrict: true });
    const before = h.book.snapshot(), revision = h.book.revision, events = [];
    const configuration = h.book.renderConfigurationRevision, resource = h.book.renderResourceRevision;
    h.book.subscribe(() => events.push(h.book.project()));
    assert.equal(h.el("appearance").value, "default");
    assert.deepEqual(h.el("appearance").children.map(option => option.value), ["default", ...presets]);
    assert.match(h.el("appearance").getAttribute("aria-describedby"), /appearance-help/);
    h.input("appearance", appearance);
    assert.deepEqual(h.book.snapshot(), before);
    assert.match(h.el("status").textContent, /Unapplied/);
    h.ui.apply();
    assert.equal(h.book.revision, revision + 1);
    assert.equal(h.book.renderConfigurationRevision, configuration + 1);
    assert.equal(h.book.renderResourceRevision, resource + 1);
    assert.equal(events.length, 1); assert.equal(events[0].schemaVersion, 8);
    assert.equal(h.book.options.appearance, appearance);
    assert.equal(JSON.parse(h.el("current").textContent).appearance, appearance);
    const after = h.book.snapshot();
    assert.deepEqual(after.files, before.files);
    for (const key of ["profile", "baselineGridPt", "pdfA", "pdfAStrict", "page", "title", "images", "fontAssets", "includeSources"])
      assert.deepEqual(after.options[key], before.options[key]);
    h.ui.apply(); assert.equal(h.book.revision, revision + 1);
    h.input("baseFontSize", "12"); h.ui.apply();
    assert.equal(h.book.options.appearance, appearance, "other profile edits preserve the applied palette");
    assert.equal(h.captures, 0, "palette edits never flush or rewrite the source editor");
  });

  test(appearance + " survives source and portable project round trips with separate resource approval", async t => {
    const book = collection(t);
    book.setPublication({ appearance, profile: "commonmark-gfm", baselineGridPt: 13 }, book.revision);
    const source = book.projectDownload();
    const parsed = await readBookProject(new File([source.blob], source.filename));
    assert.equal(parsed.schemaVersion, 8); assert.equal(parsed.options.appearance, appearance);
    const restored = createBookCollection(); t.after(() => restored.dispose());
    restored.replaceProject(parsed);
    assert.equal(serializeBookProject(restored.project()), serializeBookProject(book.project()));
    assert.deepEqual(restored.images, []); assert.deepEqual(restored.fonts, []);
    const bundle = await book.portableDownload();
    const review = await readPortableBookProject(new File([bundle.blob], bundle.filename));
    t.after(() => discardPortableBookProject(review));
    assert.throws(() => restored.replacePortableProject(review, restored.revision),
      { code: "RESOURCE_AUTHORIZATION_REQUIRED" });
    restored.replacePortableProject(review, restored.revision, { authorizeResources: true });
    assert.deepEqual(restored.snapshot(), book.snapshot());
  });
}

test("appearance uses the shared canonical validator and rejects invalid transactions atomically", t => {
  const book = collection(t);
  book.configure({ ...book.options, appearance: "charcoal" });
  const before = book.project(), revision = book.revision;
  for (const appearance of [null, false, 1, "", "default", "DARK", " dark ", "sepia", {}]) {
    assert.throws(() => book.setPublication({ appearance, baseFontSize: 16 }, revision),
      { code: "INVALID_OPTIONS" });
    assert.deepEqual(book.project(), before); assert.equal(book.revision, revision);
  }
  let reads = 0;
  assert.throws(() => normalizeBookPublication({ get appearance() { reads++; return "dark"; } }),
    { code: "INVALID_OPTIONS" });
  assert.equal(reads, 0);
});

test("only explicit appearances require version 8 and removal restores every older minimum", t => {
  const book = createBookCollection(); t.after(() => book.dispose());
  assert.equal(BOOK_SOURCE_PROJECT_VERSION, 9);
  for (const value of [{}, { appearance: undefined }]) {
    book.setPublication(value, book.revision);
    assert.equal(book.revision, 0); assert.equal(book.project().schemaVersion, 1);
    assert.equal(Object.hasOwn(book.options, "appearance"), false);
  }
  for (const [value, schema] of [[{ profile: "gfm-plus" }, 7], [{ baselineGridPt: 13 }, 6],
    [{ pdfA: "2b" }, 5], [{ baseFontSize: 12 }, 4], [{}, 1]]) {
    book.setPublication({ ...value, appearance: "auto" }, book.revision);
    assert.equal(book.project().schemaVersion, 8);
    book.setPublication(value, book.revision);
    assert.equal(book.project().schemaVersion, schema);
    assert.equal(Object.hasOwn(book.options, "appearance"), false);
  }
  book.append({ chapters: [{ path: "one.md", source: "# One" }], images: [],
    includeSources: [{ path: "note.txt", source: "Note" }] });
  book.setPublication({ appearance: "auto" }, book.revision);
  book.setPublication({}, book.revision); assert.equal(book.project().schemaVersion, 2);
  book.setPage({ size: "a4" }, book.revision);
  book.setPublication({ appearance: "auto" }, book.revision);
  book.setPublication({}, book.revision); assert.equal(book.project().schemaVersion, 3);
});

test("older schemas refuse appearance intent before portable resource decoding", async t => {
  for (let schemaVersion = 1; schemaVersion <= 7; schemaVersion++) {
    for (const appearance of ["auto", "charcoal", undefined])
      assert.throws(() => normalizeBookProject({ schemaVersion, files: [], options: { appearance } }),
        { code: "INVALID_PROJECT", message: /schema version 8/ });
  }
  assert.throws(() => normalizeBookProject({ schemaVersion: BOOK_SOURCE_PROJECT_VERSION + 1, files: [] }), { code: "INVALID_PROJECT" });
  const book = collection(t); book.setPublication({ appearance: "charcoal" }, book.revision);
  const output = await book.portableDownload(), raw = JSON.parse(await output.blob.text());
  raw.project.schemaVersion = 7; raw.images[0].data = "not base64";
  await assert.rejects(readPortableBookProject(new File([JSON.stringify(raw)], "invalid.bundle.json")),
    { code: "INVALID_PROJECT", message: /schema version 8/ });
});

test("discard, native default and staged profile defaults preserve their distinct meanings", t => {
  const h = setup(t, { appearance: "auto", profile: "gfm-plus", baseFontSize: 12 });
  const before = h.book.snapshot();
  h.input("appearance", "charcoal"); h.ui.discard();
  assert.equal(h.el("appearance").value, "auto");
  h.input("appearance", "default"); h.ui.apply();
  assert.equal(Object.hasOwn(h.book.options, "appearance"), false);
  assert.equal(h.book.options.profile, "gfm-plus"); assert.equal(h.book.options.baseFontSize, 12);
  assert.equal(h.book.project().schemaVersion, 7);
  h.input("appearance", "high-contrast-dark"); h.ui.apply();
  const revision = h.book.revision;
  h.ui.defaults(); assert.equal(h.el("appearance").value, "default");
  assert.equal(h.book.revision, revision); assert.equal(h.book.options.appearance, "high-contrast-dark");
  h.ui.apply();
  assert.equal(h.book.options.appearance, undefined); assert.equal(h.book.options.profile, undefined);
  assert.equal(h.book.options.baseFontSize, undefined); assert.equal(h.book.project().schemaVersion, 3);
  assert.deepEqual(h.book.snapshot().files, before.files);
  for (const key of ["page", "images", "fontAssets", "includeSources"])
    assert.deepEqual(h.book.snapshot().options[key], before.options[key]);
});

test("invalid or missing selections cannot silently clear a saved palette", t => {
  const h = setup(t, { appearance: "charcoal" }), before = h.book.project();
  for (const value of ["", "unknown", "DARK"]) {
    h.input("appearance", value);
    assert.throws(() => h.ui.apply(), { code: "INVALID_OPTIONS" });
    assert.deepEqual(h.book.project(), before);
    assert.match(h.el("status").textContent, /supported publication appearance/);
  }
});

test("busy and silently edited stale palette drafts cannot overwrite current settings", t => {
  const h = setup(t, { appearance: "light" });
  h.input("appearance", "dark", null); h.busy(true);
  assert.throws(() => h.ui.apply(), { code: "BOOK_BUSY" }); h.busy(false);
  h.book.setPage({ size: "letter" }, h.book.revision);
  assert.equal(h.el("appearance").value, "dark"); assert.equal(h.el("apply").disabled, true);
  assert.throws(() => h.ui.apply(), { code: "STALE_SOURCE" });
  assert.equal(h.book.options.appearance, "light");
  h.ui.discard(); h.input("appearance", "charcoal");
  h.ui.suspend(); h.ui.resume();
  assert.equal(h.el("appearance").value, "light");
  assert.equal(h.book.options.appearance, "light");
});

test("project restore updates pristine selectors while preserving dirty draft conflict checks", t => {
  const h = setup(t), saved = h.book.project();
  saved.schemaVersion = 8; saved.options.appearance = "charcoal";
  h.book.replaceProject(saved);
  assert.equal(h.el("appearance").value, "charcoal");
  h.input("appearance", "dark"); saved.options.appearance = "auto";
  h.book.replaceProject(saved);
  assert.equal(h.el("appearance").value, "dark"); assert.equal(h.el("apply").disabled, true);
  assert.throws(() => h.ui.apply(), { code: "STALE_SOURCE" });
  h.ui.discard(); assert.equal(h.el("appearance").value, "auto");
});

test("all workbench publication captures carry the applied palette and reject stale captures", async t => {
  const h = setup(t), calls = [];
  const worker = { async render(files, format, options) { calls.push({ files, format, options }); return {}; } };
  const capture = createBookCollectionCapture(h.book, worker);
  h.input("appearance", "charcoal"); h.ui.apply();
  for (const format of ["preview", "chapter-preview", "pdf", "epub", "site", "pdf-verification"])
    await capture().render(format);
  assert.equal(calls.length, 6);
  for (const call of calls) {
    assert.equal(call.options.appearance, "charcoal");
    assert.deepEqual(call.files, h.book.snapshot().files);
    for (const key of ["images", "fontAssets", "includeSources", "page"])
      assert.deepEqual(call.options[key], h.book.snapshot().options[key]);
  }
  const previous = capture();
  h.input("appearance", "high-contrast-light"); h.ui.apply();
  await assert.rejects(previous.render("pdf"), { code: "STALE_SOURCE" });
  await capture().render("pdf");
  assert.equal(calls.at(-1).options.appearance, "high-contrast-light");
});

test("applied palette changes retire PDF proofs while uncommitted palette drafts leave them usable", async t => {
  const h = setup(t, { appearance: "charcoal" }), seen = [];
  const proof = createBookPdfProof({ collection: h.book, controls: h.controls, worker: {
    async render(_files, _format, options) {
      seen.push(options.appearance);
      return { format: "book-pdf", mimeType: "application/pdf", extension: "pdf", sourceLength: 1,
        bytes: new TextEncoder().encode("%PDF-1.7\nfixture"), appearance: options.appearance };
    },
    dispose() {},
  } });
  t.after(() => proof.dispose());
  const first = await proof.render();
  h.input("appearance", "dark"); assert.equal(proof.current, first);
  h.ui.apply(); assert.equal(proof.current, null);
  await proof.render(); assert.deepEqual(seen, ["charcoal", "dark"]);
});
