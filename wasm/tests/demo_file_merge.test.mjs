import assert from "node:assert/strict";
import test from "node:test";
import { fixture, MemoryFileHandle, deferred, draftStorage, until } from "./demo_file_helpers.mjs";

// Production demo, file session and exact-text merger. DOM, file pickers,
// storage and renderer boundaries are explicit doubles; no WASM/OS proof.
const base = "Title\n\nLocal base\n\nDisk base\n";
const local = "Title\n\nMy words\n\nDisk base\n";
const disk = "Title\n\nLocal base\n\nTheir words\n";
const combined = "Title\n\nMy words\n\nTheir words\n";
const node = (f, name) => f.doc.querySelector("#direct-file-" + name);
const writes = file => file.log.filter(stage => ["create", "write", "close"].includes(stage));
async function opened(t, options) {
  const f = fixture(t, options); f.win.picked.source = base; await f.files.open();
  f.input(local); f.win.picked.source = disk; return f;
}
function choice(f, index, value, source) {
  const select = node(f, "merge-choice-" + index), custom = node(f, "merge-custom-" + index);
  assert.ok(select && custom, "The review renders explicit conflict controls.");
  select.value = value; select.dispatchEvent(new Event("change"));
  if (source !== undefined) { custom.value = source; custom.dispatchEvent(new Event("input")); }
}

test("main demo reviews and applies independent file edits without writing or replacing resource ownership", async t => {
  const f = await opened(t);
  await f.controller.importImages([new File(["<svg/>"] , "chart.svg")]);
  f.input("serif", "font"); f.input("Keep my title", "title"); f.input("gfm-plus", "profile");
  f.input("@media print { h1 { color: blue } }", "custom-css"); f.els["allow-html"].checked = true;
  const preview = f.controller.renderPreview(), render = f.renders.at(-1); render.resolve(f.output(render, "OLD HTML")); await preview;
  const html = f.els["download-html"].href, images = f.els["image-references"].textContent;
  await assert.rejects(f.files.save(), { code: "FILE_CHANGED" });
  assert.equal(node(f, "review").disabled, false);
  const review = await f.files.reviewChanges();
  assert.equal(review.source, combined); assert.deepEqual(review.conflicts, []);
  assert.equal(node(f, "merge-preview").value, combined); assert.equal(node(f, "merge-preview").readOnly, true);
  assert.equal(f.els.markdown.value, local); assert.equal(f.win.picked.source, disk);
  assert.equal(f.els["download-html"].href, html); assert.deepEqual(writes(f.win.picked), []);
  assert.deepEqual(await f.files.applyReviewedChanges(), { applied: true, dirty: true, filename: "notes.md" });
  assert.equal(f.els.markdown.value, combined); assert.equal(f.win.picked.source, disk);
  assert.equal(f.files.state.phase, "edited"); assert.equal(f.files.state.canSave, true);
  assert.equal(f.files.state.hasReview, false); assert.equal(node(f, "merge").hidden, true);
  assert.equal(f.els.font.value, "serif"); assert.equal(f.els.title.value, "Keep my title");
  assert.equal(f.els.profile.value, "gfm-plus"); assert.equal(f.els["allow-html"].checked, true);
  assert.equal(f.els["custom-css"].value, "@media print { h1 { color: blue } }");
  assert.equal(f.els["image-references"].textContent, images);
  assert.equal(f.els["download-html"].hidden, true); assert.ok(f.revoked.includes(html));
  assert.deepEqual(writes(f.win.picked), []);
  const fresh = f.controller.renderPreview(), call = f.renders.at(-1);
  assert.equal(call.source, combined); assert.deepEqual(call.options.pdfImages, render.options.pdfImages);
  call.resolve(f.output(call)); await fresh;
  await f.files.save(); assert.equal(f.win.picked.source, combined); assert.equal(f.files.state.phase, "saved");
  assert.deepEqual(writes(f.win.picked), ["create", "write", "close"]);
});

test("disk-only review preserves exact BOM, mixed line endings and Unicode through textarea and download", async t => {
  const f = fixture(t), original = "\uFEFF# 日本語😀\r\nbody\rnext\n";
  f.win.picked = new MemoryFileHandle("原稿.md", original); await f.files.open();
  const next = original.replace("body", "from disk"); f.win.picked.source = next;
  const review = await f.files.reviewChanges(); assert.equal(review.source, next);
  assert.equal(node(f, "merge-preview").value, next.replace(/\r\n?/g, "\n"));
  assert.deepEqual(await f.files.applyReviewedChanges(), { applied: true, dirty: false, filename: "原稿.md" });
  assert.equal(f.files.state.phase, "saved"); assert.equal(f.els.markdown.value, next.replace(/\r\n?/g, "\n"));
  f.controller.downloadMarkdown();
  assert.deepEqual(new Uint8Array(await f.urls.at(-1).blob.arrayBuffer()), new TextEncoder().encode(next));
  assert.equal(f.downloads.at(-1).filename, "原稿.md"); assert.deepEqual(writes(f.win.picked), []);
});

test("all visible conflicts require explicit choices and custom text is source, never markup", async t => {
  const f = fixture(t), initial = "first\n\none\n\nsecond\n\ntwo\n";
  f.win.picked.source = initial; await f.files.open();
  f.input(initial.replace("one", "mine-one").replace("two", "mine-two"));
  f.win.picked.source = initial.replace("one", "their-one").replace("two", "their-two");
  const review = await f.files.reviewChanges(); assert.equal(review.conflicts.length, 2);
  assert.equal(node(f, "merge-apply").disabled, true);
  await assert.rejects(f.files.applyReviewedChanges(), { code: "INVALID_FILE_RESOLUTION" });
  choice(f, 0, "local"); assert.equal(node(f, "merge-apply").disabled, true);
  const custom = "<script>literal source</script> 日本語😀";
  choice(f, 1, "edited", custom); assert.equal(node(f, "merge-custom-1").hidden, false);
  assert.equal(node(f, "merge-apply").disabled, false);
  node(f, "merge-apply").click(); await until(() => !f.files.state.busy && !f.files.state.hasReview);
  assert.equal(f.els.markdown.value, initial.replace("one", "mine-one").replace("two", custom));
  assert.deepEqual(writes(f.win.picked), []);
});

test("work-budget refusal presents a complete explicit choice instead of a partial merge", async t => {
  const f = fixture(t), original = "base\n".repeat(34_000), mine = "mine\n".repeat(34_000), theirs = "theirs\r\n".repeat(34_000);
  f.win.picked.source = original; await f.files.open(); f.input(mine); f.win.picked.source = theirs;
  const review = await f.files.reviewChanges();
  assert.equal(review.action, "conflict"); assert.notEqual(review.reason, "overlapping-edits");
  assert.equal(review.conflicts.length, 1); assert.equal(review.conflicts[0].endLine, null);
  assert.equal(review.conflicts[0].local, mine); assert.equal(review.conflicts[0].disk, theirs);
  choice(f, 0, "disk"); await f.files.applyReviewedChanges();
  assert.equal(f.files.state.phase, "saved"); f.controller.downloadMarkdown();
  assert.deepEqual(new Uint8Array(await f.urls.at(-1).blob.arrayBuffer()), new TextEncoder().encode(theirs));
  assert.deepEqual(writes(f.win.picked), []);
});

test("unchanged custom resolution retains its exact source instead of textarea-normalized newlines", async t => {
  const f = fixture(t), original = "first\n\nlast\n", tail = "new\r\n".repeat(34_000);
  f.win.picked.source = original; await f.files.open();
  f.input(original.replace("first", "mine")); f.win.picked.source = original + tail;
  const first = await f.files.reviewChanges(); assert.equal(first.conflicts.length, 0);
  const exactLocal = original.replace("first", "mine") + tail;
  assert.equal(first.source, exactLocal); await f.files.applyReviewedChanges();
  f.win.picked.source = original.replace("first", "theirs") + tail;
  const review = await f.files.reviewChanges();
  assert.equal(review.conflicts.length, 1); assert.equal(review.conflicts[0].endLine, null);
  assert.equal(review.conflicts[0].local, exactLocal);
  choice(f, 0, "edited");
  assert.equal(node(f, "merge-custom-0").value, exactLocal.replace(/\r\n/g, "\n"));
  await f.files.applyReviewedChanges(); f.controller.downloadMarkdown();
  assert.deepEqual(new Uint8Array(await f.urls.at(-1).blob.arrayBuffer()), new TextEncoder().encode(exactLocal));
  assert.deepEqual(writes(f.win.picked), []);
});

for (const change of ["input", "away and back", "silent edit", "composition", "disconnect"]) {
  test(change + " retires a file review without discarding the current editor", async t => {
    const f = await opened(t); await f.files.reviewChanges();
    if (change === "input") f.input("newer source");
    else if (change === "away and back") { f.input("newer source"); f.input(local); }
    else if (change === "silent edit") f.els.markdown.value = "silent newer source";
    else if (change === "composition") { f.els.markdown.dispatchEvent(new Event("compositionstart")); f.els.markdown.dispatchEvent(new Event("compositionend")); }
    else f.files.disconnect();
    const current = f.els.markdown.value;
    await assert.rejects(f.files.applyReviewedChanges(), error => ["STALE_FILE_REVIEW", "NO_CONNECTED_FILE"].includes(error.code));
    assert.equal(f.els.markdown.value, current); assert.equal(f.win.picked.source, disk); assert.deepEqual(writes(f.win.picked), []);
  });
}

test("a newer disk revision rejects Apply and requires a fresh review", async t => {
  const f = await opened(t); await f.files.reviewChanges(); f.win.picked.source = "third disk version";
  await assert.rejects(f.files.applyReviewedChanges(), { code: "FILE_CHANGED" });
  assert.equal(f.els.markdown.value, local); assert.equal(f.files.state.phase, "conflict");
  assert.deepEqual(writes(f.win.picked), []);
  const fresh = await f.files.reviewChanges(); assert.ok(fresh); assert.equal(f.files.state.hasReview, true);
});

for (const operation of ["review", "apply"]) for (const change of ["same-length edit", "same-name same-source replacement"]) {
  test("pending " + operation + " cannot gain authority after " + change, async t => {
    const f = await opened(t);
    if (operation === "apply") await f.files.reviewChanges();
    const gate = deferred(), reads = f.win.picked.counts.read;
    f.win.picked.hooks.read = () => gate.promise;
    const pending = operation === "review" ? f.files.reviewChanges() : f.files.applyReviewedChanges();
    await until(() => f.win.picked.counts.read === reads + 1);
    if (change === "same-length edit") {
      const next = local.replace("My words", "Our word"); assert.equal(next.length, local.length); f.input(next);
    } else {
      assert.equal(await f.controller.openMarkdown(new File([local], "notes.md")), true);
      assert.equal(f.files.state.filename, null, "Identical replacement has a new document owner.");
    }
    const current = f.els.markdown.value;
    gate.resolve(); await assert.rejects(pending, { code: "STALE_SOURCE" });
    assert.equal(f.els.markdown.value, current); assert.equal(f.files.state.hasReview, false);
    assert.equal(node(f, "merge").hidden, true); assert.equal(f.win.picked.source, disk);
    assert.deepEqual(writes(f.win.picked), []);
  });
}

test("acknowledging an unchanged editor preserves its prepared HTML and source bytes", async t => {
  const f = fixture(t); await f.files.open();
  const preview = f.controller.renderPreview(), call = f.renders.at(-1); call.resolve(f.output(call, "retained HTML")); await preview;
  const url = f.els["download-html"].href;
  await f.files.reviewChanges(); await f.files.applyReviewedChanges();
  assert.equal(f.files.state.phase, "saved"); assert.equal(f.els["download-html"].hidden, false);
  assert.equal(f.els["download-html"].href, url); assert.ok(!f.revoked.includes(url));
  assert.equal(f.els.markdown.value, "# Disk\n"); assert.deepEqual(writes(f.win.picked), []);
});

for (const change of ["edit", "access", "suspend", "dispose"]) {
  test("late Apply cannot install after " + change, async t => {
    const f = await opened(t, { observeAccess: true }); await f.files.reviewChanges();
    const gate = deferred(), reads = f.win.picked.counts.read; f.win.picked.hooks.read = () => gate.promise;
    const applying = f.files.applyReviewedChanges(); await until(() => f.win.picked.counts.read === reads + 1);
    if (change === "edit") f.input("fresh edit");
    else if (change === "access") { f.els.markdown.readOnly = true; f.els.markdown.readOnly = false; }
    else if (change === "suspend") f.win.dispatchEvent(new Event("pagehide"));
    else f.controller.dispose();
    const current = f.els.markdown.value;
    gate.resolve(); await assert.rejects(applying, error => ["STALE_SOURCE", "SESSION_DISPOSED"].includes(error.code));
    assert.equal(f.els.markdown.value, current); assert.equal(f.win.picked.source, disk); assert.deepEqual(writes(f.win.picked), []);
    if (change === "suspend") { f.resume(); assert.equal(f.files.state.filename, null); assert.equal(node(f, "merge").hidden, true); }
  });
}

test("changing or composing a conflict choice while Apply checks disk retires the captured choices", async t => {
  const f = fixture(t); f.win.picked.source = "old\n"; await f.files.open();
  f.input("mine\n"); f.win.picked.source = "theirs\n"; await f.files.reviewChanges();
  choice(f, 0, "edited", "reviewed custom");
  const field = node(f, "merge-custom-0"); field.dispatchEvent(new Event("compositionstart"));
  assert.equal(node(f, "merge-apply").disabled, true);
  await assert.rejects(f.files.applyReviewedChanges(), { code: "FILE_BUSY" });
  field.dispatchEvent(new Event("compositionend"));
  const gate = deferred(), reads = f.win.picked.counts.read; f.win.picked.hooks.read = () => gate.promise;
  const applying = f.files.applyReviewedChanges(); await until(() => f.win.picked.counts.read === reads + 1);
  field.value = "newer custom"; field.dispatchEvent(new Event("input"));
  gate.resolve(); await assert.rejects(applying, { code: "STALE_FILE_REVIEW" });
  assert.equal(f.els.markdown.value, "mine\n"); assert.deepEqual(writes(f.win.picked), []);
});

test("reentrant input while applying preserves newer edits and drops the file connection", async t => {
  const f = await opened(t); await f.files.reviewChanges();
  f.els.markdown.addEventListener("input", () => { f.input("newer during apply"); }, { once: true });
  await assert.rejects(f.files.applyReviewedChanges(), { code: "STALE_SOURCE" });
  assert.equal(f.els.markdown.value, "newer during apply"); assert.equal(f.files.state.filename, null);
  assert.equal(f.win.picked.source, disk); assert.deepEqual(writes(f.win.picked), []);
});

test("Apply intent fences an older browser-draft restore before its disk reread finishes", async t => {
  const db = draftStorage({ filename: "stored.md", source: "older browser copy" }), f = await opened(t, { db });
  await f.ready(); await f.files.reviewChanges();
  db.readGate = deferred(); const draftReads = db.reads;
  f.els["restore-draft"].click(); await until(() => db.reads === draftReads + 1);
  const gate = deferred(), reads = f.win.picked.counts.read; f.win.picked.hooks.read = () => gate.promise;
  const applying = f.files.applyReviewedChanges(); await until(() => f.win.picked.counts.read === reads + 1);
  db.readGate.resolve(); await until(() => !f.els["refresh-draft"].disabled);
  assert.equal(f.els.markdown.value, local); assert.match(f.els["draft-status"].textContent, /STALE_SOURCE/);
  gate.resolve(); assert.equal((await applying).applied, true); assert.equal(f.els.markdown.value, combined);
});

test("review, discard and retry stay available without a rendering worker", async t => {
  const f = await opened(t, { renderFailure: new Error("no renderer") });
  assert.equal(await f.controller.renderPreview(), false);
  node(f, "review").click(); await until(() => f.files.state.hasReview && !f.files.state.busy);
  node(f, "merge-discard").click(); assert.equal(f.files.state.hasReview, false);
  assert.equal(f.els.markdown.value, local); assert.equal(f.win.picked.source, disk);
  await f.files.reviewChanges(); await f.files.applyReviewedChanges(); assert.equal(f.els.markdown.value, combined);
  assert.deepEqual(writes(f.win.picked), []);
});
