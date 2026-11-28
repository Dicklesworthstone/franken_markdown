// Execute the actual entrypoint, preview controller, source loader and image
// manager. DOM, native sessions, bitmap decoding and surrounding UI are doubles.
import assert from "node:assert/strict";
import { File } from "node:buffer";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { FlowImageAssets, loadEmbeddedFlowImage } from "./flow-assets.js";
import { createPreviewController } from "./demo/flow_preview_controller.mjs";
import { createLocalImageSources } from "./demo/local_image_sources.mjs";
import { getFlowImageState } from "./demo/flow_image_state.mjs";
import { flowPortableProjectDownload, readPortableFlowProjectFile, consumePortableFlowProject } from "./demo/flow_portable_project.mjs";
import { image, Session, tick } from "./tests/flow_image_fixtures.mjs";

const encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j2ioAAAAASUVORK5CYII=";
const bytes = new Uint8Array(Buffer.from(encoded, "base64"));
const destination = "data:image/png;base64," + encoded;
const noop = () => {};
class Element extends EventTarget {
  value = ""; checked = false; disabled = false; files = []; style = {};
  textContent = ""; clientWidth = 640; clientHeight = 480; scrollTop = 0;
  emit(type, fields = {}) {
    const event = new Event(type);
    for (const [key, value] of Object.entries(fields)) Object.defineProperty(event, key, { value });
    this.dispatchEvent(event);
  }
}
function fixture(requestUrl = destination) {
  const markup = readFileSync(new URL("./demo/flow-canvas.html", import.meta.url), "utf8");
  const elements = new Map([...markup.matchAll(/<[^>]*\bid="([^"]+)"[^>]*>/g)].map(([tag, id]) => {
    const element = new Element(); element.checked = /\bchecked\b/.test(tag);
    element.disabled = /\bdisabled\b/.test(tag);
    return [id, element];
  }));
  const get = id => elements.get(id), document = { querySelector: selector => get(selector.slice(1)) };
  get("source").value = `# Document\n\n![embedded](<${requestUrl}>)`;
  const window = new Element(), sessions = [], owners = [], bitmaps = [], controllers = [];
  const events = [], frames = new Map(); let nextFrame = 0;
  const controls = () => ({ update: noop, invalidate() { events.push("invalidate"); }, dispose: noop });
  const bindings = {
    document, window, Event, Math, createLocalImageSources, loadEmbeddedFlowImage, getFlowImageState,
    getRenderSettingsBinding: () => ({ settings: { preview: {} }, exportOptions: () => ({}), subscribe: () => noop }),
    pdfLayoutVerificationOptions: options => options,
    createCanvasNavigationControls: () => ({ update: noop, suspend: noop, resume: noop, dispose: noop }),
    createReadingControls: controls, createExportControls: controls, createPdfVerificationControls: controls,
    createDirectoryImageControls: () => ({ clear: noop, suspend: noop, resume: noop, dispose: noop }),
    readFlowDocument: null,
    async createWorkerFlowSession(source, layout) {
      const session = new Session(); session.source = source; session.layoutOptions = layout;
      session.requests[0].url = requestUrl;
      session.dispose = () => { session.disposed = true; };
      session.replaceSource = async text => {
        session.source = text; session.edit(); session.requests[0].url = requestUrl;
      };
      const reflow = session.reflow.bind(session);
      session.reflow = options => { session.layoutOptions = { ...session.layoutOptions, ...options }; reflow(); };
      session.readingOrder = async () => ({ nodes: [{ text: session.source }], nextOffset: null });
      sessions.push(session); return session;
    },
    createPreviewController(options) {
      const controller = createPreviewController(options); controllers.push(controller); return controller;
    },
    FlowImageAssets: class extends FlowImageAssets {
      constructor(session, options) {
        super(session, { ...options, decode: (_blob, info) => {
          const bitmap = image(info.width, info.height); bitmaps.push(bitmap); return bitmap;
        } });
        owners.push({ manager: this, options });
      }
    },
    FlowCanvasRenderer: class {
      clear() { events.push("clear"); }
      async render(session) {
        return { ...session.token, totalBounds: { x: 0, y: 0, width: 640, height: 100 }, glyphs: 0 };
      }
      dispose() { this.clear(); }
    },
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame(callback) { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame: id => frames.delete(id),
  };
  const source = readFileSync(new URL("./demo/flow-canvas.js", import.meta.url), "utf8");
  const body = source.replace(/^import [^;\n]+;\n/gm, "");
  assert(!body.includes("import "));
  runInNewContext(body, bindings, { filename: "flow-canvas.js" });
  async function settle() {
    for (let attempt = 0; attempt < 100; attempt++) {
      const pending = [...frames.values()]; frames.clear(); pending.forEach(callback => callback());
      await controllers.at(-1).whenIdle(); await tick();
      if (!frames.size && !owners.some(owner => owner.manager.busy)
          && controllers.at(-1).state.status === "ready") return;
    }
    assert.fail("demo did not settle");
  }
  return { get, window, sessions, owners, bitmaps, events, controllers, settle,
    imageState: getFlowImageState(get("source")),
    dispose: () => controllers.forEach(controller => controller.dispose()) };
}

test("demo loads self-contained images without a file picker and explicit revoke survives updates", async t => {
  const f = fixture(); t.after(f.dispose); await f.settle();
  const source = f.get("source").value;
  assert.equal(f.get("embedded-images").checked, true);
  assert.equal(f.get("clear-images").disabled, false);
  assert.deepEqual(f.sessions.at(-1).writes[0].bytes, bytes);
  assert.equal(f.owners[0].options.retainSourceBytes, true);
  f.get("clear-images").emit("click"); await f.settle();
  assert.equal(f.get("embedded-images").checked, false);
  assert.equal(f.get("clear-images").disabled, true);
  assert.equal(f.owners[0].manager.disposed, true);
  assert.equal(f.bitmaps[0].closed, 1);
  assert.equal(f.sessions.at(-1).writes.length, 0);
  assert(f.events.includes("invalidate") && f.events.includes("clear"));
  for (const [element, event] of [["source", "input"], ["restart", "click"], ["source", "fmd-document-replaced"]]) {
    f.get(element).emit(event); await f.settle();
    assert.equal(f.get("embedded-images").checked, false);
    assert.equal(f.sessions.at(-1).writes.length, 0);
  }
  assert.equal(f.get("source").value, source);
  assert.equal(f.owners.length, 1, "source updates cannot silently grant image authority again");
});

test("demo captures grants per generation and only the explicit toggle enables embedded images again", async t => {
  const f = fixture(); t.after(f.dispose); await f.settle();
  f.get("clear-images").emit("click"); await f.settle();
  f.get("images").files = [new File([bytes], "selected.png")];
  f.get("images").emit("change"); await f.settle();
  const owner = f.owners.at(-1);
  assert.equal(f.get("embedded-images").checked, false);
  assert.equal(f.sessions.at(-1).writes.length, 0, "selecting files does not authorize inline bytes");
  f.get("embedded-images").checked = true; // A draft control edit is not a new owner.
  const context = { signal: new AbortController().signal, maxBytes: bytes.length };
  assert.equal(await owner.options.load({ url: destination }, context), null);
  assert.deepEqual(await owner.options.load({ url: "selected.png" }, context), bytes);
  f.get("embedded-images").emit("change"); await f.settle();
  assert(owner.manager.disposed);
  assert.deepEqual(f.sessions.at(-1).writes[0].bytes, bytes);
  assert.equal(f.get("clear-images").disabled, false);
});

test("persisted page suspension revokes embedded authorization until the user opts in again", async t => {
  const f = fixture(); t.after(f.dispose); await f.settle();
  f.window.emit("pagehide", { persisted: true });
  assert.equal(f.get("embedded-images").checked, false);
  assert.equal(f.get("embedded-images").disabled, true);
  assert.equal(f.bitmaps[0].closed, 1);
  f.window.emit("pageshow", { persisted: true }); await f.settle();
  assert.equal(f.get("embedded-images").disabled, false);
  assert.equal(f.get("embedded-images").checked, false);
  assert.equal(f.sessions.at(-1).writes.length, 0);
  f.get("embedded-images").checked = true; f.get("embedded-images").emit("change"); await f.settle();
  assert.deepEqual(f.sessions.at(-1).writes[0].bytes, bytes);
});

test("a portable source replacement activates exact stored images and ordinary replacement revokes them", async t => {
  const output = await flowPortableProjectDownload(
    { filename: "saved.md", source: "![saved](kept.png)" }, {},
    { sources: createLocalImageSources([new File([bytes], "kept.png")]), embedded: false });
  const review = await readPortableFlowProjectFile(new File([output.blob], output.filename));
  const restored = consumePortableFlowProject(review, { authorizeImages: true });
  const f = fixture("kept.png"); t.after(f.dispose); await f.settle();
  assert.equal(f.sessions.at(-1).writes.length, 0);
  f.get("source").value = review.document.source;
  f.imageState.replace(restored.sources, { embedded: restored.embedded });
  f.get("source").emit("fmd-document-replaced", {
    imageOwnership: f.imageState.current, imageOwnershipChanged: true,
  });
  f.get("source").emit("input");
  await f.settle();
  assert.deepEqual(f.sessions.at(-1).writes[0].bytes, bytes);
  assert.equal(f.get("embedded-images").checked, false);
  const manager = f.owners.at(-1).manager;
  assert.equal(f.owners.at(-1).options.retainSourceBytes, true);
  f.get("source").emit("fmd-document-replaced"); await f.settle();
  assert.equal(f.imageState.current.sources.count, 0);
  assert.equal(f.sessions.at(-1).writes.length, 0);
  assert(manager.disposed);
});
