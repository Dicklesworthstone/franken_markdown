import assert from "node:assert/strict";
import test from "node:test";
import { createSourceControls, createSourceEditingControls } from "../demo/flow_document.mjs";
import { createFileControls } from "../demo/flow_file_controls.mjs";
import { deferred, MemoryFileHandle } from "./flow_file_fixtures.mjs";
import { sourceAccessFixture } from "./flow_access_fixture.mjs";

// Deliberate DOM double: native EventTarget, File, Blob and object URLs; no
// browser focus, transient activation, beforeunload UI or OS acceptance claim.
class Element extends EventTarget {
  constructor(tag, document) {
    super();
    this.tagName = tag;
    this.ownerDocument = document;
    this.children = [];
    this.style = {};
    this.attributes = {};
    this._value = "";
    this._text = "";
    this.disabled = this.readOnly = false;
    this.selectionStart = this.selectionEnd = 0;
    this.selectionDirection = "none";
  }
  set value(value) {
    this._value =
      this.tagName === "textarea" ? String(value).replace(/\r\n?/g, "\n") : String(value);
  }
  get value() {
    return this._value;
  }
  set textContent(value) {
    this._text = String(value);
    this.children = [];
  }
  get textContent() {
    return this._text + this.children.map((child) => child.textContent).join("");
  }
  append(...children) {
    for (const child of children) {
      child.parentNode = this;
      this.children.push(child);
    }
  }
  insertBefore(node, reference) {
    node.parentNode = this;
    const index = this.children.indexOf(reference);
    if (index < 0) this.children.push(node);
    else this.children.splice(index, 0, node);
  }
  get nextSibling() {
    return this.parentNode?.children[this.parentNode.children.indexOf(this) + 1] ?? null;
  }
  setAttribute(name, value) {
    this.attributes[name] = String(value);
  }
  removeAttribute(name) {
    delete this.attributes[name];
    delete this[name];
  }
  querySelector(selector) {
    if (selector === `#${this.id}`) return this;
    for (const child of this.children) {
      const found = child.querySelector(selector);
      if (found) return found;
    }
    return null;
  }
  focus() {
    this.ownerDocument.activeElement = this;
  }
  setSelectionRange(start, end, direction = "none") {
    this.selectionStart = start;
    this.selectionEnd = end;
    this.selectionDirection = direction;
  }
  closest() {
    return null;
  }
}
class Document extends Element {
  constructor() {
    super("document");
    this.ownerDocument = this;
  }
  createElement(tag) {
    return new Element(tag, this);
  }
}
function setup({ supported = true, observeAccess = false } = {}) {
  const root = new Document(),
    window = new EventTarget(),
    urls = new Set();
  const add = (id, tag = "button") => {
    const el = root.createElement(tag);
    el.id = id;
    root.append(el);
    return el;
  };
  const source = add("source", "textarea"),
    filename = add("source-filename", "input");
  source.value = "# Initial\n";
  filename.value = "draft.md";
  const access = observeAccess ? sourceAccessFixture([source, filename]) : null;
  const open = add("open-markdown", "input"),
    prepare = add("prepare-markdown"),
    download = add("source-download", "a"),
    status = add("source-status", "p");
  let images = true,
    replacements = 0,
    confirmation = true,
    picked = new MemoryFileHandle(),
    saved = new MemoryFileHandle("new.md", "");
  let pickerCalls = 0,
    savePickerCalls = 0;
  Object.assign(window, { isSecureContext: supported, confirm: () => confirmation });
  if (supported)
    Object.assign(window, {
      showOpenFilePicker(options) {
        pickerCalls++;
        assert.equal(options.multiple, false);
        return Promise.resolve([picked]);
      },
      showSaveFilePicker(options) {
        savePickerCalls++;
        assert.ok(options.suggestedName);
        return Promise.resolve(saved);
      },
    });
  const controls = createSourceControls({
    sourceEditor: source,
    filename,
    open,
    prepare,
    download,
    status,
    urls: {
      createObjectURL(blob) {
        const url = URL.createObjectURL(blob);
        urls.add(url);
        return url;
      },
      revokeObjectURL(url) {
        urls.delete(url);
        URL.revokeObjectURL(url);
      },
    },
    onReplace() {
      images = false;
      replacements++;
      source.dispatchEvent(new Event("fmd-document-replaced"));
    },
  });
  const editing = createSourceEditingControls({
    sourceEditor: source,
    undo: add("source-undo"),
    redo: add("source-redo"),
    query: add("source-find", "input"),
    ignoreCase: add("source-find-insensitive", "input"),
    previous: add("source-find-previous"),
    next: add("source-find-next"),
    replacement: add("source-replacement", "input"),
    replace: add("source-replace"),
    replaceAll: add("source-replace-all"),
    status: add("source-edit-status", "p"),
  });
  const make = () => createFileControls({ root, window, controls, sourceEditor: source, filename });
  let files = make();
  return {
    root,
    window,
    source,
    filename,
    controls,
    editing,
    urls,
    download,
    access,
    get files() {
      return files;
    },
    get picked() {
      return picked;
    },
    get saved() {
      return saved;
    },
    get images() {
      return images;
    },
    authorizeImages() {
      images = true;
    },
    get replacements() {
      return replacements;
    },
    get pickerCalls() {
      return pickerCalls;
    },
    get savePickerCalls() {
      return savePickerCalls;
    },
    pick(value) {
      picked = value;
    },
    target(value) {
      saved = value;
    },
    confirm(value) {
      confirmation = value;
    },
    edit(value) {
      source.value = value;
      source.setSelectionRange(value.length, value.length);
      source.dispatchEvent(new Event("input"));
    },
    suspend() {
      files.dispose();
    },
    resume() {
      files = make();
    },
    el(id) {
      return root.querySelector(`#${id}`);
    },
    dispose() {
      files.dispose();
      editing.dispose();
      controls.dispose();
      for (const url of urls) URL.revokeObjectURL(url);
    },
  };
}
async function settled(h) {
  for (let i = 0; i < 100 && h.files.state.busy; i++)
    await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.files.state.busy, null);
}
function key(window, values = {}) {
  const event = new Event("keydown", { cancelable: true });
  Object.assign(event, { key: "s", ctrlKey: true, ...values });
  window.dispatchEvent(event);
  return event;
}

test("native panel is labeled, mounted beside source downloads and reused after suspension", () => {
  const h = setup();
  assert.equal(h.el("file-status").attributes.role, "status");
  assert.equal(h.el("file-save").attributes["aria-describedby"], "file-help file-status");
  assert.equal(h.el("source-status").nextSibling.id, "file-controls");
  const panel = h.el("file-controls");
  h.suspend();
  h.resume();
  assert.equal(h.el("file-controls"), panel);
  assert.equal(h.files.state.filename, null);
  h.dispose();
});

test("unsupported browser retains ordinary source I/O and shortcut prepares explicit download", async () => {
  const h = setup({ supported: false });
  assert.equal(h.el("file-open").disabled, true);
  assert.equal(h.el("file-save-as").disabled, true);
  assert.match(h.el("file-status").textContent, /ordinary file input/);
  assert.equal(h.el("prepare-markdown").disabled, false);
  h.edit("# Offline without renderer");
  assert.equal(key(h.window).defaultPrevented, true);
  assert.equal(await (await fetch(h.download.href)).text(), "# Offline without renderer");
  assert.equal(h.download.hidden, false);
  assert.equal(h.files.state.phase, "unlinked");
  assert.match(h.el("file-status").textContent, /Click the source Download/);
  h.dispose();
  assert.equal(h.urls.size, 0);
});

test("actual source controls preserve imported BOM/CRLF through direct file save", async () => {
  const h = setup(),
    file = new MemoryFileHandle("unicode.md", "\uFEFF# A\r\n日本語\r");
  h.pick(file);
  await h.files.open();
  assert.equal(h.source.value, "\uFEFF# A\n日本語\n");
  const bytes = file.entry.bytes.slice();
  await h.files.save();
  assert.deepEqual(file.entry.bytes, bytes);
  assert.equal(h.replacements, 1);
  h.dispose();
});

test("saving leaves undo/redo and document identity intact", async () => {
  const h = setup();
  await h.files.open();
  h.edit("# Edited");
  const replacements = h.replacements;
  await h.files.save();
  assert.equal(h.replacements, replacements);
  assert.equal(h.files.state.phase, "saved");
  assert.equal(h.editing.undo(), true);
  assert.equal(h.source.value, "# Disk\n");
  assert.equal(h.files.state.phase, "edited");
  assert.equal(h.editing.redo(), true);
  assert.equal(h.files.state.phase, "saved");
  h.dispose();
});

test("Save as renames source without revoking image authority or resetting history", async () => {
  const h = setup();
  h.edit("# New document");
  await h.files.saveAs();
  assert.equal(h.filename.value, "new.md");
  assert.equal(h.replacements, 0);
  assert.equal(h.images, true);
  assert.equal(h.editing.undo(), true);
  assert.equal(h.source.value, "# Initial\n");
  assert.equal(h.files.state.phase, "edited");
  h.dispose();
});

test("conflict workflow retains edits, offers native Blob recovery download and explicit reload", async () => {
  const h = setup();
  await h.files.open();
  h.edit("# My recovery");
  h.picked.source = "# External";
  await assert.rejects(h.files.save(), { code: "FILE_CHANGED" });
  assert.equal(h.el("file-save").disabled, true);
  assert.match(h.el("file-status").textContent, /Disk conflict/);
  h.files.backup();
  assert.equal(await (await fetch(h.download.href)).text(), "# My recovery");
  h.el("file-keep").dispatchEvent(new Event("click"));
  assert.equal(h.root.activeElement, h.source);
  assert.equal(h.files.state.phase, "conflict");
  h.confirm(false);
  assert.equal((await h.files.reload()).opened, false);
  assert.equal(h.source.value, "# My recovery");
  h.confirm(true);
  await h.files.reload();
  assert.equal(h.source.value, "# External");
  assert.equal(h.files.state.phase, "saved");
  assert.equal(h.urls.size, 0);
  h.dispose();
});

test("Ctrl/Cmd+S invokes picker synchronously and Shift selects Save as", async () => {
  const h = setup();
  h.edit("# New");
  assert.equal(key(h.window, { ctrlKey: false, metaKey: true }).defaultPrevented, true);
  assert.equal(h.savePickerCalls, 1);
  await settled(h);
  h.target(new MemoryFileHandle("another.md", ""));
  assert.equal(key(h.window, { shiftKey: true }).defaultPrevented, true);
  assert.equal(h.savePickerCalls, 2);
  await settled(h);
  assert.equal(h.files.state.filename, "another.md");
  assert.equal(key(h.window, { altKey: true }).defaultPrevented, false);
  assert.equal(key(h.window, { repeat: true }).defaultPrevented, true);
  assert.equal(h.savePickerCalls, 2);
  h.dispose();
});

test("composition disables file commands and does not steal IME shortcuts", async () => {
  const h = setup();
  await h.files.open();
  h.source.dispatchEvent(new Event("compositionstart"));
  assert.equal(h.el("file-open").disabled, true);
  assert.equal(key(h.window).defaultPrevented, false);
  await assert.rejects(h.files.save(), { code: "FILE_BUSY" });
  h.source.dispatchEvent(new Event("compositionend"));
  assert.equal(h.el("file-open").disabled, false);
  h.source.readOnly = true;
  await assert.rejects(h.files.save(), { code: "FILE_BUSY" });
  h.dispose();
});

test("source and filename composition keep file actions blocked until both finish", async (t) => {
  const h = setup();
  t.after(() => h.dispose());
  await h.files.open();
  h.source.dispatchEvent(new Event("compositionstart"));
  h.filename.dispatchEvent(new Event("compositionstart"));
  h.source.dispatchEvent(new Event("compositionend"));
  assert.equal(h.el("file-save-as").disabled, true);
  assert.equal(h.el("file-backup").disabled, true);
  assert.equal(key(h.window).defaultPrevented, false);
  await assert.rejects(h.files.save(), { code: "FILE_BUSY" });
  h.filename.dispatchEvent(new Event("compositionend"));
  assert.equal(h.el("file-save-as").disabled, false);
  assert.equal(h.el("file-backup").disabled, false);
});

test("filename composition retires a pending Save as even if it ends without an input", async (t) => {
  const h = setup(), held = deferred();
  t.after(() => h.dispose());
  h.window.showSaveFilePicker = () => held.promise;
  const saving = h.files.saveAs();
  h.filename.dispatchEvent(new Event("compositionstart"));
  h.filename.dispatchEvent(new Event("compositionend"));
  held.resolve(h.saved);
  await assert.rejects(saving, { code: "STALE_SOURCE" });
  assert.equal(h.saved.source, "");
  assert.equal(h.saved.counts.create ?? 0, 0);
  assert.equal(h.filename.value, "draft.md");
  assert.equal(h.files.state.filename, null);
});

for (const field of ["source", "filename"]) {
  for (const property of ["readOnly", "disabled"]) {
    test(`${field} ${property} round trip during staged save aborts before close`, async (t) => {
      const h = setup({ observeAccess: true });
      t.after(() => h.dispose());
      await h.files.open();
      h.edit("# Unsaved 日本語\n");
      h.picked.hooks.write = () => {
        h[field][property] = true;
        h[field][property] = false;
        assert(h.access.pendingRecords > 0, "observer delivery has not occurred");
      };
      await assert.rejects(h.files.save(), { code: "STALE_SOURCE" });
      assert.equal(h.picked.source, "# Disk\n");
      assert.equal(h.picked.counts.close ?? 0, 0);
      assert.equal(h.picked.counts.abort, 1);
      assert.equal(h.source.value, "# Unsaved 日本語\n");
      delete h.picked.hooks.write;
      // Consume older access records before capturing a fresh, explicit save.
      h[field][property] = true;
      h[field][property] = false;
      await h.files.save();
      assert.equal(h.picked.source, "# Unsaved 日本語\n");
      assert.equal(h.files.state.phase, "saved");
    });
  }
  test(`${field} removal and reinsertion retire a staged write`, async (t) => {
    const h = setup({ observeAccess: true });
    t.after(() => h.dispose());
    await h.files.open();
    h.edit("# Keep editing\n");
    h.picked.hooks.write = () => {
      h.access.mount(h[field], false);
      h.access.mount(h[field], true);
    };
    await assert.rejects(h.files.save(), { code: "STALE_SOURCE" });
    assert.equal(h.picked.source, "# Disk\n");
    assert.equal(h.picked.counts.close ?? 0, 0);
    assert.equal(h.source.value, "# Keep editing\n");
    h.dispose();
    assert.equal(h.access.observerCount, 0);
  });
}

test("draft restoration and ordinary import detach file ownership without losing source", async () => {
  const h = setup();
  await h.files.open();
  h.controls.replace({ filename: "recovered.md", source: "recovery" });
  assert.equal(h.files.state.filename, null);
  assert.equal(h.source.value, "recovery");
  await h.files.open();
  await h.controls.openFile(new File(["imported"], "imported.md"));
  assert.equal(h.files.state.filename, null);
  assert.equal(h.source.value, "imported");
  h.dispose();
});

test("pending ordinary import blocks native access without disabling it permanently", async () => {
  const h = setup(),
    held = deferred();
  const file = new File(["imported"], "imported.md");
  Object.defineProperty(file, "arrayBuffer", { value: () => held.promise });
  const opening = h.controls.openFile(file);
  await assert.rejects(h.files.open(), { code: "FILE_BUSY" });
  assert.equal(h.pickerCalls, 0);
  held.resolve(new TextEncoder().encode("imported").buffer);
  await opening;
  await h.files.open();
  assert.equal(h.pickerCalls, 1);
  h.dispose();
});

test("suspension removes capabilities and late picker cannot reconnect after resume", async () => {
  const h = setup(),
    pending = deferred();
  h.window.showOpenFilePicker = () => pending.promise;
  const opening = h.files.open();
  h.suspend();
  h.resume();
  pending.resolve([new MemoryFileHandle()]);
  await assert.rejects(opening, { code: "SESSION_DISPOSED" });
  assert.equal(h.files.state.filename, null);
  assert.equal(h.source.value, "# Initial\n");
  h.dispose();
});

test("beforeunload warning follows actual unsaved source and is removed on save/dispose", async () => {
  const h = setup();
  const unload = () => {
    const event = new Event("beforeunload", { cancelable: true });
    Object.defineProperty(event, "returnValue", { value: "", writable: true });
    h.window.dispatchEvent(event);
    return event.defaultPrevented;
  };
  assert.equal(unload(), false);
  h.edit("unsaved");
  assert.equal(unload(), true);
  await h.files.saveAs();
  assert.equal(unload(), false);
  h.edit("newer");
  assert.equal(unload(), true);
  h.dispose();
  assert.equal(unload(), false);
});

test("button failure shows bounded diagnostic, not native exception text", async () => {
  const h = setup();
  h.window.showOpenFilePicker = () => {
    throw new Error("/private/user/path");
  };
  h.el("file-open").dispatchEvent(new Event("click"));
  await settled(h);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.el("file-status").textContent.includes("/private/user/path"), false);
  assert.match(h.el("file-status").textContent, /FILE_OPERATION_FAILED/);
  h.dispose();
});

test("file-name text is inserted as text, not interpreted as HTML", async () => {
  const h = setup();
  h.pick(new MemoryFileHandle("&amp;.md", "# Good"));
  await h.files.open();
  assert.match(h.el("file-status").textContent, /&amp;\.md/);
  h.dispose();
});

const mergeBase = "Title\n\nLocal base\n\nDisk base\n";
const mergeLocal = "Title\n\nMy words\n\nDisk base\n";
const mergeDisk = "Title\n\nLocal base\n\nTheir words\n";
const mergeResult = "Title\n\nMy words\n\nTheir words\n";
async function mergeHost(options) {
  const h = setup(options);
  h.pick(new MemoryFileHandle("notes.md", mergeBase));
  await h.files.open();
  h.authorizeImages();
  h.edit(mergeLocal);
  h.picked.source = mergeDisk;
  return h;
}

test("Flow review and Apply are undoable source edits preserving image ownership until explicit Save", async () => {
  const h = await mergeHost();
  h.controls.prepareDownload();
  assert.equal(h.download.hidden, false);
  h.el("file-review").dispatchEvent(new Event("click"));
  await settled(h);
  assert.equal(h.el("file-merge").hidden, false);
  assert.equal(h.el("file-merge-preview").value, mergeResult);
  assert.equal(h.el("file-merge-preview").readOnly, true);
  assert.equal(h.el("file-merge-apply").disabled, false);
  assert.equal(h.source.value, mergeLocal);
  assert.equal(h.picked.counts.permission ?? 0, 0);
  h.el("file-merge-apply").dispatchEvent(new Event("click"));
  await settled(h);
  assert.equal(h.source.value, mergeResult);
  assert.equal(h.picked.source, mergeDisk);
  assert.equal(h.picked.counts.create ?? 0, 0);
  assert.equal(h.images, true);
  assert.equal(h.replacements, 1);
  assert.equal(h.download.hidden, true);
  assert.equal(h.files.state.dirty, true);
  assert.equal(h.el("file-merge").hidden, true);
  h.editing.undo();
  assert.equal(h.source.value, mergeLocal);
  assert.equal(h.images, true);
  h.editing.redo();
  assert.equal(h.source.value, mergeResult);
  await h.files.save();
  assert.equal(h.picked.source, mergeResult);
  assert.equal(h.files.state.phase, "saved");
  h.dispose();
});

test("conflict choices and custom resolutions are required individually before Apply", async () => {
  const h = setup(), original = "first\n\none\n\nsecond\n\ntwo\n";
  h.pick(new MemoryFileHandle("notes.md", original));
  await h.files.open();
  h.edit(original.replace("one", "left one").replace("two", "left two"));
  h.picked.source = original.replace("one", "right one").replace("two", "right two");
  await h.files.reviewChanges();
  assert.equal(h.el("file-merge-apply").disabled, true);
  const first = h.el("file-merge-choice-0"), second = h.el("file-merge-choice-1");
  first.value = "disk"; first.dispatchEvent(new Event("change"));
  assert.equal(h.el("file-merge-apply").disabled, true);
  second.value = "edited"; second.dispatchEvent(new Event("change"));
  const custom = h.el("file-merge-custom-1");
  assert.equal(custom.hidden, false);
  custom.value = "shared 😀 "; custom.dispatchEvent(new Event("input"));
  assert.equal(h.el("file-merge-apply").disabled, false);
  custom.dispatchEvent(new Event("compositionstart"));
  assert.equal(h.el("file-merge-apply").disabled, true);
  assert.throws(() => h.files.applyReviewedChanges(), { code: "FILE_BUSY" });
  custom.dispatchEvent(new Event("compositionend"));
  await h.files.applyReviewedChanges();
  assert.equal(h.source.value, original.replace("one", "right one").replace("two", "shared 😀 two"));
  assert.equal(h.picked.counts.create ?? 0, 0);
  h.dispose();
});

test("disk-only merges preserve exact imported bytes across repeated Apply, undo and redo", async () => {
  const h = setup(), original = "\uFEFF# 日本語\r\nA\rB\n";
  h.pick(new MemoryFileHandle("notes.md", original));
  await h.files.open();
  h.picked.source = original.replace("A", "first 😀");
  await h.files.reviewChanges(); await h.files.applyReviewedChanges();
  const first = h.picked.source;
  assert.equal(h.controls.snapshot().source, first);
  assert.equal(h.files.state.dirty, false);
  h.picked.source = first.replace("B", "second");
  await h.files.reviewChanges(); await h.files.applyReviewedChanges();
  const second = h.picked.source;
  assert.equal(h.controls.snapshot().source, second);
  h.editing.undo();
  assert.equal(h.controls.snapshot().source, first);
  h.editing.undo();
  assert.equal(h.controls.snapshot().source, original);
  h.editing.redo(); h.editing.redo();
  assert.equal(h.controls.snapshot().source, second);
  assert.equal(h.picked.counts.create ?? 0, 0);
  h.dispose();
});

test("typing, renaming and explicit discard retire the displayed review without losing source", async () => {
  const h = await mergeHost();
  await h.files.reviewChanges();
  h.edit("newer source");
  assert.equal(h.el("file-merge").hidden, true);
  await assert.rejects(h.files.applyReviewedChanges(), { code: "STALE_FILE_REVIEW" });
  assert.equal(h.source.value, "newer source");
  await h.files.reviewChanges();
  h.filename.value = "other.md";
  h.filename.dispatchEvent(new Event("input"));
  assert.equal(h.el("file-merge").hidden, true);
  assert.equal(h.el("file-review").disabled, true);
  h.filename.value = "notes.md"; h.filename.dispatchEvent(new Event("input"));
  await h.files.reviewChanges();
  h.el("file-merge-discard").dispatchEvent(new Event("click"));
  assert.equal(h.el("file-merge").hidden, true);
  assert.equal(h.source.value, "newer source");
  assert.equal(h.picked.counts.create ?? 0, 0);
  h.dispose();
});

test("a newer disk version rejects visible review Apply without touching source or resources", async () => {
  const h = await mergeHost();
  await h.files.reviewChanges();
  h.picked.source = mergeDisk.replace("Their words", "Changed again");
  await assert.rejects(h.files.applyReviewedChanges(), { code: "FILE_CHANGED" });
  assert.equal(h.source.value, mergeLocal);
  assert.equal(h.images, true);
  assert.equal(h.el("file-merge").hidden, true);
  assert.equal(h.files.state.phase, "conflict");
  assert.equal(h.picked.counts.create ?? 0, 0);
  h.dispose();
});

for (const action of ["readOnly", "disabled", "detach", "replace", "suspend"])
  test(`${action} while Apply reads the file retires the review and preserves current source`, async () => {
    const h = await mergeHost({ observeAccess: action !== "replace" && action !== "suspend" });
    await h.files.reviewChanges();
    const pending = deferred(), started = deferred();
    h.picked.hooks.read = () => { started.resolve(); return pending.promise; };
    const applying = h.files.applyReviewedChanges();
    await started.promise;
    if (action === "replace") h.controls.replace(h.controls.snapshot());
    else if (action === "suspend") h.suspend();
    else if (action === "detach") { h.access.mount(h.source, false); h.access.mount(h.source, true); }
    else { h.source[action] = true; h.source[action] = false; }
    pending.resolve();
    await assert.rejects(applying, { code: action === "suspend" ? "SESSION_DISPOSED" : "STALE_SOURCE" });
    assert.equal(h.source.value, mergeLocal);
    assert.equal(h.picked.counts.create ?? 0, 0);
    assert.equal(h.el("file-merge").hidden, true);
    h.dispose();
  });

test("a resolution changed while Apply reads cannot install the previously chosen text", async () => {
  const h = setup();
  h.pick(new MemoryFileHandle("notes.md", "old\n"));
  await h.files.open(); h.edit("mine\n"); h.picked.source = "theirs\n";
  await h.files.reviewChanges();
  const choice = h.el("file-merge-choice-0");
  choice.value = "local"; choice.dispatchEvent(new Event("change"));
  const pending = deferred(), started = deferred();
  h.picked.hooks.read = () => { started.resolve(); return pending.promise; };
  const applying = h.files.applyReviewedChanges();
  await started.promise;
  assert.equal(choice.disabled, true);
  choice.value = "disk"; choice.dispatchEvent(new Event("change"));
  pending.resolve();
  await assert.rejects(applying, { code: "STALE_FILE_REVIEW" });
  assert.equal(h.source.value, "mine\n");
  assert.equal(h.picked.counts.create ?? 0, 0);
  h.dispose();
});

for (const action of ["edit", "same-text replacement", "lock round trip"])
  test(`source host ${action} during Apply notification cannot retain old file authority`, async () => {
    const h = await mergeHost({ observeAccess: action === "lock round trip" });
    await h.files.reviewChanges();
    const reenter = () => {
      h.source.removeEventListener("input", reenter);
      if (action === "edit") h.edit("newest source");
      else if (action === "same-text replacement") h.controls.replace(h.controls.snapshot());
      else { h.source.readOnly = true; h.source.readOnly = false; }
    };
    h.source.addEventListener("input", reenter);
    await assert.rejects(h.files.applyReviewedChanges(), { code: "STALE_SOURCE" });
    assert.equal(h.files.state.filename, null);
    assert.equal(h.source.value, action === "edit" ? "newest source" : mergeResult);
    assert.equal(h.picked.counts.create ?? 0, 0);
    h.dispose();
  });

test("file reviews are cleared on suspension and cannot regain authority on resume", async () => {
  const h = await mergeHost();
  await h.files.reviewChanges();
  const panel = h.el("file-merge");
  h.suspend(); h.resume();
  assert.equal(h.el("file-merge"), panel);
  assert.equal(panel.hidden, true);
  assert.equal(h.el("file-review").disabled, true);
  assert.equal(h.el("file-merge-apply").disabled, true);
  assert.equal(h.source.value, mergeLocal);
  assert.equal(h.files.state.filename, null);
  h.dispose();
});
