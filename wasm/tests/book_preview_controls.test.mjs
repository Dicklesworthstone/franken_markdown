// Actual preview controller/codec/frame builder; explicit DOM, editor and worker
// doubles. Native-browser HTML parsing/CSP and generated WASM are separate gates.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { File } from "node:buffer";
import { createBookCollection } from "../demo/book_collection.mjs";
import { createBookControls } from "../demo/book_controls.mjs";
import { createBookPreviewControls } from "../demo/book_preview_controls.mjs";

const tick = () => new Promise((resolve) => setImmediate(resolve));
const gate = () => {
  let resolve, reject;
  const promise = new Promise((a, b) => {
    resolve = a;
    reject = b;
  });
  return { promise, resolve, reject };
};
class Element extends EventTarget {
  value = "";
  checked = false;
  disabled = false;
  children = [];
  contentWindow = {};
  attributes = new Map();
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
  }
  replaceChildren(...children) {
    this.children = children;
  }
  click() {
    this.dispatchEvent(new Event("click"));
  }
}
const required = [
  ...readFileSync(new URL("../demo/book.html", import.meta.url), "utf8").matchAll(/id="([^"]+)"/g),
].map((match) => match[1]);
const pages = [
  { path: "one.html", source: "guide/one.md", title: "One", html: '<h1 id="one">One</h1>' },
  { path: "two.html", source: "two.md", title: "Two", html: '<h1 id="two">Two</h1>' },
];
const output = (value = pages) => ({
  format: "book-preview",
  bytes: new TextEncoder().encode(JSON.stringify({ schema: "fmd-book-preview-v1", pages: value })),
});
function setup(t, { sourceHost = false, external = false, onSearchRequest } = {}) {
  const el = Object.fromEntries(required.map((id) => [id, new Element()]));
  const root = { querySelector: (query) => el[query.slice(1)], createElement: () => new Element() },
    host = new EventTarget();
  const jobs = [],
    timers = new Map(),
    subscriptions = new Set();
  let serial = 0,
    rev = 0,
    cancels = 0,
    invalid = false,
    disposed = false;
  const files = [
      { path: "guide/one.md", source: "# One" },
      { path: "two.md", source: "# Two" },
    ],
    images = [{ destination: "figure.svg", bytes: new Uint8Array([1]) }];
  const collection = sourceHost ? createBookCollection() : {
    files,
    subscribe(fn) {
      subscriptions.add(fn);
      return () => subscriptions.delete(fn);
    },
    snapshot() {
      return { files: structuredClone(files), options: { images: structuredClone(images) } };
    },
  };
  if (sourceHost) collection.append({ chapters: files, images });
  const controls = sourceHost ? createBookControls({ root, collection,
    worker: { cancel() {}, dispose() {}, render() { throw new Error("Publication is not part of this preview test"); } },
  }) : {
    captureProject() {
      if (invalid) throw new Error("Invalid current setting");
    },
    checkpoint: () => `${rev}:${el["chapter-source"].value}:${el["font-scale"].value}`,
  };
  const worker = {
    cancel() {
      cancels++;
    },
    dispose() {
      disposed = true;
    },
    render(f, format, options) {
      const pending = gate();
      jobs.push({ ...pending, files: f, format, options });
      return pending.promise;
    },
  };
  let nonce = 0;
  const opened = [];
  const view = createBookPreviewControls({
    root,
    controls,
    collection,
    worker,
    window: host,
    onSearchRequest,
    externalLink: external ? { panel: el["preview-external"], destination: el["preview-external-target"],
      button: el["preview-external-open"], openWindow: (...args) => { opened.push(args); return null; } } : undefined,
    crypto: {
      getRandomValues(bytes) {
        bytes.fill(++nonce);
        return bytes;
      },
    },
    timers: {
      setTimeout(fn, ms) {
        timers.set(++serial, { fn, ms });
        return serial;
      },
      clearTimeout(id) {
        timers.delete(id);
      },
    },
  });
  t.after(() => view.dispose());
  if (sourceHost) t.after(() => controls.dispose());
  const fire = async (ms) => {
    for (const [id, job] of [...timers])
      if (job.ms === ms) {
        timers.delete(id);
        job.fn();
      }
    await tick();
  };
  const message = (
    value,
    { origin = "null", source = el["preview-frame"].contentWindow, channel } = {},
  ) => {
    channel ??= el["preview-frame"].srcdoc.match(/nonce="([a-f0-9]+)"/)?.[1];
    host.dispatchEvent(
      Object.assign(new Event("message"), {
        source,
        origin,
        data: { schemaVersion: 1, channel, ...value },
      }),
    );
  };
  return {
    view,
    opened,
    controls,
    collection,
    el,
    jobs,
    files,
    images,
    message,
    fire,
    timers,
    get cancels() {
      return cancels;
    },
    get disposed() {
      return disposed;
    },
    invalid(value) {
      invalid = value;
    },
    changed() {
      rev++;
      for (const fn of subscriptions) fn();
    },
  };
}
async function built(h) {
  const pending = h.view.build();
  h.jobs.at(-1).resolve(output());
  await pending;
  h.message({ kind: "ready" });
}
test("book external links remain in the sandbox until a separate explicit parent action", async (t) => {
  const h = setup(t, { external: true }); await built(h);
  const original = h.el["preview-frame"].srcdoc, source = structuredClone(h.files);
  for (const [href, shown, label] of [
    ["HTTPS://EXAMPLE.com/guide", "https://example.com/guide", "Open website"],
    ["mailto:author@example.com", "mailto:author@example.com", "Open email app"],
    ["tel:+15551234567", "tel:+15551234567", "Open phone app"],
  ]) {
    const count = h.opened.length;
    h.message({ kind: "link", href });
    assert.equal(h.el["preview-frame"].srcdoc, original);
    assert.equal(h.el["preview-external"].hidden, false);
    assert.equal(h.el["preview-external-target"].textContent, shown);
    assert.equal(h.el["preview-external-open"].textContent, label);
    assert.equal(h.opened.length, count);
    h.el["preview-external-open"].click();
    assert.deepEqual(h.opened.at(-1), [shown, "_blank", "noopener,noreferrer"]);
  }
  assert.deepEqual(h.files, source); assert.equal(h.jobs.length, 1);
});
test("book external actions belong to the current chapter and exact editor checkpoint", async (t) => {
  for (const revoke of [
    h => { h.el["chapter-source"].value = "unsent source"; },
    h => { h.el["font-scale"].value = "unsent setting"; },
    h => { h.controls.sourceBusy = true; },
    h => h.changed(),
    h => h.el["chapter-source"].dispatchEvent(new Event("compositionstart")),
    h => h.el["preview-next"].click(),
    h => h.el["preview-cancel"].click(),
    h => h.view.suspend(),
    h => h.view.dispose(),
  ]) {
    const h = setup(t, { external: true }); await built(h);
    h.message({ kind: "link", href: "https://example.com" });
    revoke(h); h.el["preview-external-open"].click();
    assert.equal(h.opened.length, 0); assert.equal(h.el["preview-external-open"].disabled, true);
  }
});
test("only the current opaque reader may offer a book link; unsafe replacements revoke it", async (t) => {
  const h = setup(t, { external: true }); await built(h);
  const previous = h.el["preview-frame"].srcdoc.match(/nonce="([a-f0-9]+)"/)[1];
  for (const options of [{ origin: "https://example.com" }, { source: {} }, { channel: "f".repeat(32) }]) {
    h.message({ kind: "link", href: "https://example.com" }, options);
    assert.equal(h.el["preview-external"].hidden, true);
  }
  for (const href of ["//example.com", "javascript:alert(1)", "data:text/html,a", "file:///private",
    "blob:https://example.com/id", "https://example.com/%0d", "unknown.html#chapter"]) {
    h.message({ kind: "link", href: "https://example.com" });
    h.message({ kind: "link", href }); h.el["preview-external-open"].click();
    assert.equal(h.el["preview-external"].hidden, true); assert.equal(h.opened.length, 0);
  }
  h.message({ kind: "link", href: "https://example.com" });
  h.message({ kind: "link", href: "two.html#two" });
  assert.equal(h.el["preview-pages"].value, "1");
  assert.equal(h.el["preview-external"].hidden, true);
  h.message({ kind: "link", href: "https://example.com" }, { channel: previous });
  h.el["preview-external-open"].click(); assert.equal(h.opened.length, 0);
});
test("explicit build routes all chapters/assets through preview format and uses an opaque sandbox", async (t) => {
  const h = setup(t);
  assert.equal(h.jobs.length, 0);
  await built(h);
  assert.equal(h.jobs[0].format, "preview");
  assert.deepEqual(h.jobs[0].files, h.files);
  assert.deepEqual(h.jobs[0].options.images, h.images);
  assert.equal(h.el["preview-frame"].attributes.get("sandbox"), "allow-scripts");
  assert.equal(h.el["preview-pages"].children.length, 2);
  assert.match(h.el["preview-status"].textContent, /not PDF pagination/);
});
test("chapter selection, next/previous and generated cross-links preserve the editor", async (t) => {
  const h = setup(t);
  await built(h);
  const original = structuredClone(h.files);
  h.el["preview-next"].click();
  assert.equal(h.el["preview-pages"].value, "1");
  h.el["preview-previous"].click();
  assert.equal(h.el["preview-pages"].value, "0");
  h.message({ kind: "link", href: "two.html#two" });
  assert.equal(h.el["preview-pages"].value, "1");
  assert.deepEqual(h.files, original);
  assert.equal(h.jobs.length, 1);
  h.message({ kind: "missing-fragment" });
  assert.match(h.el["preview-status"].textContent, /fragment was not found/);
});
test("messages from other origins, windows, old channels and external links cannot navigate", async (t) => {
  const h = setup(t);
  await built(h);
  const before = h.el["preview-frame"].srcdoc;
  for (const options of [
    { origin: "https://example.org" },
    { source: {} },
    { channel: "f".repeat(32) },
  ])
    h.message({ kind: "link", href: "two.html" }, options);
  h.message({ kind: "link", href: "https://example.org" });
  assert.equal(h.el["preview-frame"].srcdoc, before);
  assert.match(h.el["preview-status"].textContent, /No navigation/);
});
test("query-bearing chapter links navigate the captured book without opening their query", async (t) => {
  const h = setup(t, { external: true });
  await built(h);
  const original = structuredClone(h.files);
  h.message({ kind: "link", href: "two.html?next=https://example.org/other.html#two" });
  assert.equal(h.el["preview-pages"].value, "1");
  assert.match(h.el["preview-frame"].srcdoc, /,"two"\);<\/script>/);
  assert.equal(h.el["preview-frame"].srcdoc.includes("example.org"), false);
  assert.equal(h.el["preview-external"].hidden, true);
  h.message({ kind: "link", href: "?mode=read#two%3Fdetails" });
  assert.equal(h.el["preview-pages"].value, "1");
  assert.match(h.el["preview-frame"].srcdoc, /,"two\?details"\);<\/script>/);
  h.message({ kind: "link", href: "index.html?mode=read#one" });
  assert.equal(h.el["preview-pages"].value, "0");
  assert.match(h.el["preview-frame"].srcdoc, /,"one"\);<\/script>/);
  assert.equal(h.jobs.length, 1);
  assert.equal(h.opened.length, 0);
  assert.deepEqual(h.files, original);
});
test("edits clear existing content immediately and stale worker completions cannot replace newer previews", async (t) => {
  const h = setup(t);
  await built(h);
  const old = h.view.build(),
    check = assert.rejects(old, { code: "STALE_SOURCE" });
  h.changed();
  assert(!h.el["preview-frame"].srcdoc.includes("script nonce"));
  const newer = h.view.build();
  h.jobs[2].resolve(output());
  await newer;
  const current = h.el["preview-frame"].srcdoc;
  h.jobs[1].resolve(output());
  await check;
  assert.equal(h.el["preview-frame"].srcdoc, current);
  assert(h.cancels > 0);
});
test("unreported raw DOM edits fence navigation and worker publication", async (t) => {
  const h = setup(t);
  await built(h);
  h.el["font-scale"].value = "invalid";
  h.message({ kind: "link", href: "two.html" });
  assert.match(h.el["preview-status"].textContent, /STALE_SOURCE/);
  assert(h.el["preview-pages"].disabled);
  const work = h.view.build();
  h.el["chapter-source"].value = "unreported";
  h.jobs.at(-1).resolve(output());
  await assert.rejects(work, { code: "STALE_SOURCE" });
  assert.equal(h.el["chapter-source"].value, "unreported");
});
test("automatic preview coalesces edits and pauses through composition", async (t) => {
  const h = setup(t);
  h.el["preview-auto"].checked = true;
  h.changed();
  h.changed();
  assert.equal([...h.timers.values()].filter((job) => job.ms === 600).length, 1);
  h.el["chapter-source"].dispatchEvent(new Event("compositionstart"));
  await h.fire(600);
  assert.equal(h.jobs.length, 0);
  h.el["chapter-source"].dispatchEvent(new Event("compositionend"));
  await h.fire(600);
  assert.equal(h.jobs.length, 1);
  h.jobs[0].resolve(output());
  await tick();
  assert(h.el["preview-frame"].srcdoc.includes("script nonce"));
});
for (const [field, finalAfterEnd] of [["chapter-source", false], ["chapter-source", true], ["chapter-path", true]])
  test(`automatic preview resumes after the real ${field} host captures final input ${finalAfterEnd ? "after" : "before"} compositionend`, async t => {
    const h = setup(t, { sourceHost: true }), input = h.el[field];
    h.el["preview-auto"].checked = true;
    input.dispatchEvent(new Event("compositionstart"));
    input.value = field === "chapter-source" ? "日本" : "guide/日本.md";
    input.dispatchEvent(new Event("input"));
    await h.fire(600); assert.equal(h.jobs.length, 0);
    const final = field === "chapter-source" ? "日本語" : "guide/日本語.md";
    const commit = () => { input.value = final; input.dispatchEvent(new Event("input")); };
    if (!finalAfterEnd) commit();
    input.dispatchEvent(new Event("compositionend"));
    if (finalAfterEnd) commit();
    assert.equal(h.controls.sourceBusy, true);
    assert.equal([...h.timers.values()].filter(job => job.ms === 600).length, 0);
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(h.controls.sourceBusy, false);
    assert.equal([...h.timers.values()].filter(job => job.ms === 600).length, 1);
    await h.fire(600);
    assert.equal(h.jobs.length, 1);
    assert.deepEqual(h.jobs[0].files, h.collection.files);
    assert.equal(h.jobs[0].files[0][field === "chapter-source" ? "source" : "path"], final);
    h.jobs[0].resolve(output(pages.map((page, index) => ({ ...page, source: h.collection.files[index].path }))));
    await tick();
    assert(h.el["preview-frame"].srcdoc.includes("script nonce"));
  });
test("automatic preview resumes from the complete imported book after source ownership releases", async t => {
  const h = setup(t, { sourceHost: true });
  h.el["preview-auto"].checked = true;
  const hold = gate(), file = new File(["# Imported"], "third.md");
  file.arrayBuffer = async () => { await hold.promise; return new TextEncoder().encode("# Imported").buffer; };
  const pending = h.controls.importFiles([file]);
  assert(h.controls.sourceBusy); await h.fire(600); assert.equal(h.jobs.length, 0);
  hold.resolve(); await pending;
  assert.equal([...h.timers.values()].filter(job => job.ms === 600).length, 1);
  await h.fire(600); assert.equal(h.jobs.length, 1);
  assert.deepEqual(h.jobs[0].files, h.collection.files);
  assert.equal(h.jobs[0].files.at(-1).source, "# Imported");
  h.jobs[0].resolve(output(h.collection.files.map((file, index) => ({
    path: `chapter-${index}.html`, source: file.path, title: file.path, html: "<p>Preview</p>",
  }))));
  await tick(); assert(h.el["preview-frame"].srcdoc.includes("script nonce"));
});
for (const action of ["cancel", "suspend"])
  test(`finishing source composition cannot restart automatic preview after ${action}`, async t => {
    const h = setup(t, { sourceHost: true });
    h.el["preview-auto"].checked = true;
    h.el["chapter-source"].dispatchEvent(new Event("compositionstart"));
    h.el["chapter-source"].value = "Final source";
    h.el["chapter-source"].dispatchEvent(new Event("input"));
    h.el["chapter-source"].dispatchEvent(new Event("compositionend"));
    if (action === "cancel") h.el["preview-cancel"].click(); else h.view.suspend();
    await new Promise(resolve => setTimeout(resolve, 0)); await h.fire(600);
    assert.equal(h.jobs.length, 0); assert.equal(h.timers.size, 0);
    assert.equal(h.el["preview-auto"].checked, false);
    if (action === "suspend") h.view.resume();
    await built(h);
    assert.equal(h.jobs[0].files[0].source, "Final source");
  });
test("invalid current settings never render old model values", async (t) => {
  const h = setup(t);
  h.invalid(true);
  await assert.rejects(h.view.build(), /Invalid current setting/);
  assert.equal(h.jobs.length, 0);
  assert.match(h.el["preview-status"].textContent, /Invalid current setting/);
});
test("wrong format and chapter maps fail without displaying any partial result", async (t) => {
  for (const result of [
    { ...output(), format: "book-site" },
    output([...pages].reverse()),
    output([{ ...pages[0], source: "different.md" }, pages[1]]),
  ]) {
    const h = setup(t),
      pending = h.view.build();
    h.jobs[0].resolve(result);
    await assert.rejects(pending, { code: "INVALID_BOOK_PREVIEW" });
    assert(h.el["preview-pages"].disabled);
  }
});
test("cancel and suspension clear previews, cancel workers and switch automatic preview off", async (t) => {
  const h = setup(t);
  await built(h);
  h.el["preview-auto"].checked = true;
  h.el["preview-cancel"].click();
  assert(!h.el["preview-auto"].checked);
  assert(!h.el["preview-frame"].srcdoc.includes("script nonce"));
  h.view.suspend();
  await assert.rejects(h.view.build(), { code: "PREVIEW_CLOSED" });
  h.view.resume();
  await built(h);
  assert.equal(h.jobs.length, 2);
});
test("reader readiness requires a verified message, not an iframe load event", async (t) => {
  const h = setup(t),
    pending = h.view.build();
  h.jobs[0].resolve(output());
  await pending;
  h.el["preview-frame"].dispatchEvent(new Event("load"));
  await h.fire(10000);
  assert.match(h.el["preview-status"].textContent, /PREVIEW_FRAME_FAILED/);
  assert(h.el["preview-pages"].disabled);
});
test("dispose fences late replies and removes subscriptions and event handlers", async (t) => {
  const h = setup(t),
    pending = h.view.build();
  h.view.dispose();
  h.jobs[0].resolve(output());
  await assert.rejects(pending, { code: "STALE_SOURCE" });
  assert(h.disposed);
  assert.equal(h.timers.size, 0);
  h.el["preview-build"].click();
  assert.equal(h.jobs.length, 1);
});

test("generated Search this book link activates only the current reader-owned search panel", async (t) => {
  let requests = 0;
  const h = setup(t, { external: true, onSearchRequest: () => requests++ }); await built(h);
  const previous = h.el["preview-frame"].srcdoc.match(/nonce="([a-f0-9]+)"/)[1];
  for (const options of [{ origin: "https://example.com" }, { source: {} }, { channel: "f".repeat(32) }])
    h.message({ kind: "link", href: "./~fmd-search.html" }, options);
  assert.equal(requests, 0);
  h.message({ kind: "link", href: "https://example.com" });
  h.message({ kind: "link", href: "./~fmd-search.html" });
  assert.equal(requests, 1); assert.equal(h.el["preview-external"].hidden, true);
  assert.equal(h.jobs.length, 1);
  h.message({ kind: "link", href: "two.html#two" });
  h.message({ kind: "link", href: "~fmd-search.html" }, { channel: previous });
  assert.equal(requests, 1);
  h.message({ kind: "link", href: "~fmd-search.html" }); assert.equal(requests, 2);
  h.el["chapter-source"].value = "unsent edit";
  h.message({ kind: "link", href: "./~fmd-search.html" }); assert.equal(requests, 2);
});
test("search navigation verifies the exact current source and native page before opening its fragment", async (t) => {
  const h = setup(t); const original = structuredClone(h.files), checkpoint = h.controls.checkpoint();
  let checks = 0;
  const work = h.view.openDestination({ source: "two.md", path: "two.html", fragment: "two" },
    checkpoint, () => { checks++; });
  assert.equal(h.jobs.length, 1);
  h.jobs[0].resolve(output()); await work;
  assert.equal(h.el["preview-pages"].value, "1");
  assert.match(h.el["preview-frame"].srcdoc, /two/);
  assert(checks >= 4); assert.deepEqual(h.files, original);
});
test("search navigation refuses stale books before work, foreign pages and revoked query selections after work", async (t) => {
  for (const mode of ["stale-before", "foreign-page", "query-after", "source-after"]) {
    const h = setup(t), checkpoint = h.controls.checkpoint();
    let active = true;
    if (mode === "stale-before") h.el["chapter-source"].value = "unsent";
    const work = h.view.openDestination({ source: "two.md",
      path: mode === "foreign-page" ? "foreign.html" : "two.html", fragment: "two" },
      checkpoint, () => { if (!active) throw Object.assign(new Error("Old query"), { code: "STALE_SEARCH" }); });
    const rejected = assert.rejects(work, error => ["STALE_SOURCE", "STALE_SEARCH", "INVALID_BOOK_PREVIEW"].includes(error.code));
    if (mode === "stale-before") assert.equal(h.jobs.length, 0);
    else {
      if (mode === "query-after") active = false;
      if (mode === "source-after") h.el["chapter-source"].value = "newer";
      h.jobs[0].resolve(output());
    }
    await rejected;
    assert.match(h.el["preview-frame"].srcdoc, /Build a preview/);
  }
});
test("search navigation preserves a newer preview when an older selection finishes late", async (t) => {
  const h = setup(t), checkpoint = h.controls.checkpoint();
  const old = h.view.openDestination({ source: "guide/one.md", path: "one.html", fragment: "one" }, checkpoint);
  const rejected = assert.rejects(old, error => error.code === "STALE_SOURCE");
  const next = h.view.openDestination({ source: "two.md", path: "two.html", fragment: "two" }, checkpoint);
  h.jobs[1].resolve(output()); await next;
  const frame = h.el["preview-frame"].srcdoc;
  h.jobs[0].resolve(output()); await rejected;
  assert.equal(h.el["preview-frame"].srcdoc, frame); assert.equal(h.el["preview-pages"].value, "1");
});
