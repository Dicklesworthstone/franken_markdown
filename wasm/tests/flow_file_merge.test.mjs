import assert from "node:assert/strict";
import test from "node:test";
import { documentSnapshot } from "../demo/flow_document.mjs";
import { createFileDocumentSession } from "../demo/flow_file_session.mjs";
import { deferred, MemoryFileHandle } from "./flow_file_fixtures.mjs";

// Production session and bounded three-way merger; only the file system and
// source host are explicit doubles. Native Node File/Blob/UTF-8 are exercised.
function host(extra = {}) {
  let value = { filename: "draft.md", source: "draft" }, blocked = false, applied = 0;
  const session = createFileDocumentSession({
    readDocument: () => value,
    replaceDocument: next => { value = next; session.detach(); session.changed(); },
    renameDocument: filename => { value = { ...value, filename }; session.changed(); },
    applySource: (next, expected) => {
      assert.deepEqual(value, expected);
      value = documentSnapshot(next); applied++; session.changed();
    },
    isBlocked: () => blocked,
    ...extra,
  });
  return {
    session,
    get document() { return value; },
    get applied() { return applied; },
    edit(source, notify = true) { value = { ...value, source }; if (notify) session.changed(); },
    rename(filename) { value = { ...value, filename }; session.changed(); },
    block() { blocked = true; session.changed(); },
    async open(source) {
      const file = new MemoryFileHandle("notes.md", source);
      await session.open(() => [file], () => true);
      return file;
    },
  };
}
const base = "Title\n\nLocal base\n\nDisk base\n";
const local = "Title\n\nMy words\n\nDisk base\n";
const disk = "Title\n\nLocal base\n\nTheir words\n";
const combined = "Title\n\nMy words\n\nTheir words\n";
const code = value => ({ code: value });
const writes = file => file.log.filter(stage => ["create", "write", "close"].includes(stage));

test("a detected conflict can be reviewed and applied without writing, then saved normally", async () => {
  const h = host(), file = await h.open(base);
  h.edit(local); file.source = disk;
  await assert.rejects(h.session.save(), code("FILE_CHANGED"));
  assert.equal(h.session.state.phase, "conflict");
  const permissionCount = file.counts.permission;
  const review = await h.session.reviewChanges();
  assert.equal(review.source, combined);
  assert.equal(review.action, "merged");
  assert.deepEqual(review.conflicts, []);
  assert.ok(Object.isFrozen(review) && Object.isFrozen(review.conflicts));
  assert.equal(h.document.source, local);
  assert.equal(h.session.state.phase, "conflict");
  assert.equal(h.session.state.hasReview, true);
  assert.equal(JSON.stringify(h.session.state).includes("My words"), false);
  assert.deepEqual(writes(file), []);
  assert.deepEqual(await h.session.applyReview(review), { applied: true, dirty: true, filename: "notes.md" });
  assert.equal(h.document.source, combined);
  assert.equal(h.applied, 1);
  assert.equal(file.source, disk);
  assert.equal(file.counts.permission, permissionCount);
  assert.deepEqual(writes(file), []);
  assert.equal(h.session.state.phase, "edited");
  assert.equal(h.session.state.canSave, true);
  assert.equal(h.session.review, null);
  await h.session.save();
  assert.equal(file.source, combined);
  assert.equal(h.session.state.phase, "saved");
  assert.deepEqual(writes(file), ["create", "write", "close"]);
});

test("independent word changes within a paragraph merge with BOM, Unicode and CRLF intact", async () => {
  const h = host(), original = "\uFEFF日本語 alpha beta gamma delta 😀\r\n";
  const file = await h.open(original);
  h.edit(original.replace("beta", "LOCAL"));
  file.source = original.replace("delta", "DISK");
  const review = await h.session.reviewChanges();
  assert.equal(review.source, original.replace("beta", "LOCAL").replace("delta", "DISK"));
  await h.session.applyReview(review);
  await h.session.save();
  assert.deepEqual(file.entry.bytes, new TextEncoder().encode(review.source));
});

test("all independent conflict regions require a choice and keep surrounding changes", async () => {
  const h = host(), original = "first\n\none\n\nsecond\n\ntwo\n";
  const file = await h.open(original);
  h.edit(original.replace("one", "left one").replace("two", "left two"));
  file.source = original.replace("one", "right one").replace("two", "right two");
  const review = await h.session.reviewChanges();
  assert.equal(review.conflicts.length, 2);
  assert.ok(review.conflicts.every(Object.isFrozen));
  for (const choices of [[], [{ index: 0, choice: "local" }],
    [{ index: 0, choice: "local" }, { index: 0, choice: "disk" }],
    [{ index: 0, choice: "invalid" }, { index: 1, choice: "disk" }]])
    await assert.rejects(h.session.applyReview(review, choices), code("INVALID_FILE_RESOLUTION"));
  assert.equal(h.applied, 0);
  await h.session.applyReview(review, [{ index: 1, choice: "disk" }, { index: 0, choice: "local" }]);
  assert.equal(h.document.source, original.replace("one", "left one").replace("two", "right two"));
  assert.deepEqual(writes(file), []);
});

test("custom conflict text is explicit and resolution accessors are never evaluated", async () => {
  const h = host(), file = await h.open("before\n\nold\n\nafter\n");
  h.edit("before\n\nmine\n\nafter\n"); file.source = "before\n\ntheirs\n\nafter\n";
  const review = await h.session.reviewChanges();
  let read = false;
  await assert.rejects(h.session.applyReview(review, [{ index: 0, choice: "edited",
    get source() { read = true; return "wrong"; } }]), code("INVALID_FILE_RESOLUTION"));
  assert.equal(read, false);
  await assert.rejects(h.session.applyReview(review, [{ index: 0, choice: "edited", source: "\uD800" }]), code("INVALID_FILE_RESOLUTION"));
  await h.session.applyReview(review, [{ index: 0, choice: "edited", source: "our 日本語 😀" }]);
  assert.equal(h.document.source, "before\n\nour 日本語 😀\n\nafter\n");
  assert.deepEqual(writes(file), []);
});

test("merged output must still fit the UTF-8 source budget", async () => {
  const h = host(), file = await h.open("old\n");
  h.edit("mine\n"); file.source = "theirs\n";
  const review = await h.session.reviewChanges();
  await assert.rejects(h.session.applyReview(review, [{ index: 0, choice: "edited",
    source: "日".repeat(1_400_000) }]), code("BUDGET_EXCEEDED"));
  assert.equal(h.document.source, "mine\n");
  assert.equal(h.applied, 0);
  assert.deepEqual(writes(file), []);
});

test("bounded merge refusal offers an explicit complete-source choice", async () => {
  const h = host(), original = "line\n".repeat(34_000), file = await h.open(original);
  h.edit(`local\n${original}`); file.source = `${original}disk\n`;
  const review = await h.session.reviewChanges();
  assert.equal(review.action, "conflict");
  assert.equal(review.reason, "merge-budget");
  assert.equal(review.conflicts.length, 1);
  assert.equal(review.conflicts[0].endLine, null);
  assert.equal(review.conflicts[0].local, h.document.source);
  assert.equal(review.conflicts[0].disk, file.source);
  await assert.rejects(h.session.applyReview(review), code("INVALID_FILE_RESOLUTION"));
  await h.session.applyReview(review, [{ index: 0, choice: "local" }]);
  assert.equal(h.document.source, `local\n${original}`);
  assert.equal(h.session.state.dirty, true);
  assert.deepEqual(writes(file), []);
});

for (const [localSource, diskSource, expectedAction, expectedDirty] of [
  [base, disk, "disk", false], [local, local, "unchanged", false],
  [local, base, "local", true], [base, base, "unchanged", false],
]) test(`review handles ${expectedAction} (${expectedDirty ? "unsaved" : "matching"}) without a write`, async () => {
  const h = host(), file = await h.open(base);
  h.edit(localSource); file.source = diskSource;
  const review = await h.session.reviewChanges();
  assert.equal(review.action, expectedAction);
  const result = await h.session.applyReview(review);
  assert.equal(result.dirty, expectedDirty);
  assert.equal(h.session.state.dirty, expectedDirty);
  assert.deepEqual(writes(file), []);
});

test("disk changes after review refuse Apply and require a fresh review", async () => {
  const h = host(), file = await h.open(base);
  h.edit(local); file.source = disk;
  const review = await h.session.reviewChanges();
  file.source = disk.replace("Their words", "Newer words");
  await assert.rejects(h.session.applyReview(review), code("FILE_CHANGED"));
  assert.equal(h.document.source, local);
  assert.equal(h.applied, 0);
  assert.equal(h.session.review, null);
  assert.equal(h.session.state.phase, "conflict");
  const next = await h.session.reviewChanges();
  await h.session.applyReview(next);
  assert.equal(h.document.source, combined.replace("Their words", "Newer words"));
  assert.deepEqual(writes(file), []);
});

for (const action of ["edit", "silent edit", "rename", "detach", "block", "dispose"])
  test(`${action} during disk review cannot publish stale source`, async () => {
    const h = host(), file = await h.open(base), pending = deferred(), started = deferred();
    h.edit(local); file.source = disk;
    file.hooks.read = () => { started.resolve(); return pending.promise; };
    const running = h.session.reviewChanges();
    await started.promise;
    if (action === "edit") h.edit("newer");
    else if (action === "silent edit") h.edit("newer", false);
    else if (action === "rename") h.rename("different.md");
    else if (action === "block") h.block();
    else h.session[action]();
    pending.resolve();
    await assert.rejects(running, code(action === "dispose" ? "SESSION_DISPOSED" : "STALE_SOURCE"));
    assert.equal(h.session.review, null);
    assert.equal(h.applied, 0);
    assert.deepEqual(writes(file), []);
  });

for (const action of ["edit", "silent edit", "discard", "detach", "dispose"])
  test(`${action} during Apply read cannot change the editor or advance its baseline`, async () => {
    const h = host(), file = await h.open(base), pending = deferred(), started = deferred();
    h.edit(local); file.source = disk;
    const review = await h.session.reviewChanges();
    file.hooks.read = () => { started.resolve(); return pending.promise; };
    const running = h.session.applyReview(review);
    await started.promise;
    if (action === "edit") h.edit("newer");
    else if (action === "silent edit") h.edit("newer", false);
    else if (action === "discard") h.session.discardReview();
    else h.session[action]();
    pending.resolve();
    await assert.rejects(running, code(action === "dispose" ? "SESSION_DISPOSED"
      : action === "discard" ? "STALE_FILE_REVIEW" : "STALE_SOURCE"));
    assert.equal(h.applied, 0);
    assert.deepEqual(writes(file), []);
  });

test("silently changed source and obsolete review objects cannot borrow a newer review", async () => {
  const h = host(), file = await h.open(base);
  h.edit(local); file.source = disk;
  const first = await h.session.reviewChanges();
  h.edit("unannounced", false);
  await assert.rejects(h.session.applyReview(first), code("STALE_FILE_REVIEW"));
  h.edit(local);
  const second = await h.session.reviewChanges();
  await assert.rejects(h.session.applyReview(first), code("STALE_FILE_REVIEW"));
  assert.equal(h.session.review, second);
  await h.session.applyReview(second);
  assert.equal(h.document.source, combined);
});

test("resolution descriptor traps cannot replace source and then authorize an old result", async () => {
  const h = host(), file = await h.open("old\n");
  h.edit("mine\n"); file.source = "theirs\n";
  const review = await h.session.reviewChanges();
  const choice = new Proxy({ index: 0, choice: "local" }, {
    getOwnPropertyDescriptor(target, key) { h.edit("newest"); return Reflect.getOwnPropertyDescriptor(target, key); },
  });
  await assert.rejects(h.session.applyReview(review, [choice]), code("STALE_SOURCE"));
  assert.equal(h.document.source, "newest");
  assert.equal(h.applied, 0);
  assert.deepEqual(writes(file), []);
});

test("discard while a review is reading cannot publish the cancelled review", async () => {
  const h = host(), file = await h.open(base), pending = deferred(), started = deferred();
  file.hooks.read = () => { started.resolve(); return pending.promise; };
  const running = h.session.reviewChanges();
  await started.promise;
  h.session.discardReview(); pending.resolve();
  await assert.rejects(running, code("STALE_FILE_REVIEW"));
  assert.equal(h.session.review, null);
  assert.deepEqual(writes(file), []);
});

for (const action of ["detach", "wrong source", "discard"])
  test(`host ${action} while applying disconnects authority without writing`, async () => {
    let h;
    h = host({ applySource(next) {
      h.edit(action === "wrong source" ? "host chose something else" : next.source);
      if (action === "detach") h.session.detach();
      if (action === "discard") h.session.discardReview();
    } });
    const file = await h.open(base); h.edit(local); file.source = disk;
    const review = await h.session.reviewChanges();
    await assert.rejects(h.session.applyReview(review), code("STALE_SOURCE"));
    assert.equal(h.session.state.filename, null);
    assert.equal(h.session.review, null);
    assert.deepEqual(writes(file), []);
  });

test("uncertain writes cannot be cleared by merging and legacy hosts explicitly refuse Apply", async () => {
  const h = host(), file = await h.open(base);
  h.edit(local);
  file.hooks.close = () => { throw new Error("unknown close outcome"); };
  await assert.rejects(h.session.save(), code("FILE_SAVE_UNCERTAIN"));
  const count = file.counts.read;
  await assert.rejects(h.session.reviewChanges(), code("FILE_SAVE_UNCERTAIN"));
  assert.equal(h.session.state.phase, "uncertain");
  assert.equal(file.counts.read, count);
  assert.equal(h.session.state.canReview, false);
  const legacy = host({ applySource: undefined });
  await legacy.open(base);
  await assert.rejects(legacy.session.reviewChanges(), code("FILE_MERGE_UNAVAILABLE"));
  assert.equal(legacy.session.state.canReview, false);
});
