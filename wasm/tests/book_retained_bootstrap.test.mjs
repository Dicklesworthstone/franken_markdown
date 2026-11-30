import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";

// Execute the actual publisher bootstrap with only its imported constructors
// replaced. This proves selection/ownership/lifecycle wiring, not DOM rendering
// or loading the generated WASM binary. No production source body is rewritten.
const source = readFileSync(new URL("../demo/book.js", import.meta.url), "utf8");
let serial = 0;
async function bootstrap(failPreview = false, failDiagnostics = false, failReaderSearch = false) {
  const workers = [], instances = new Map(), status = new Map();
  const window = new EventTarget(); window.confirm = () => true;
  const document = { querySelector(selector) {
    if (!status.has(selector)) status.set(selector, { textContent: "" });
    return status.get(selector);
  } };
  const context = {
    createBookWorker(options = {}) {
      const worker = { options, disposed: 0, dispose() { this.disposed++; } };
      workers.push(worker); return worker;
    },
    createBookCollection: () => ({}),
    createBookPublicationWorker() {
      const worker = { options: {}, disposed: 0, dispose() { this.disposed++; } };
      workers.push(worker); return worker;
    },
    normalizeBookProject: value => value,
    readBookProject: value => value,
    readBookSourceFile: value => value,
    serializeBookProject: value => value,
  };
  for (const name of ["Controls", "FontControls", "InspectionControls", "LinkControls", "SourceDiagnosticsControls",
    "LibraryControls", "PdfControls", "PublicationControls", "PreviewControls", "SearchControls", "ReaderSearchControls",
    "ImageControls", "FileControls", "DirectoryControls", "SourceFolderControls", "EditionControls",
    "SourceHistoryControls", "SourceFormattingControls", "SourceRenameControls"]) {
    context[`createBook${name}`] = options => {
      if (name === "PreviewControls" && failPreview) throw Error("intentional startup failure");
      if (name === "SourceDiagnosticsControls" && failDiagnostics) throw Error("intentional diagnostic startup failure");
      if (name === "ReaderSearchControls" && failReaderSearch) throw Error("intentional search startup failure");
      const instance = { options, suspended: 0, resumed: 0, disposed: 0,
        focus() { this.focused = (this.focused ?? 0) + 1; },
        openDestination(...args) { this.destination = args; return "opened"; },
        suspend() { this.suspended++; }, resume() { this.resumed++; },
        dispose() { this.disposed++; options.worker?.dispose(); options.publisher?.dispose(); }, detach() {}, reset() {} };
      if (name === "FileControls") instance.controls = options.controls;
      instances.set(name, instance); return instance;
    };
  }
  for (const name of ["Font", "Inspection", "Link", "Pdf", "Image", "SourceDiagnostics"]) context[`createBook${name}Panel`] = () => {};
  const key = `__fmdRetainedBootstrap${serial++}`;
  let replacements = 0;
  const code = source.replace(/^import\s*\{([^}]+)\}\s*from\s*"([^"]+)";/gm, (_all, symbols) => {
    const names = symbols.split(",").map(name => name.trim()).filter(Boolean);
    for (const name of names) assert.equal(typeof context[name], "function", `unhandled production import: ${name}`);
    const dependency = names.map(name => `export const ${name} = globalThis.${key}.${name};`).join("\n");
    replacements++;
    return `import { ${names.join(", ")} } from "data:text/javascript;base64,${Buffer.from(dependency).toString("base64")}";`;
  });
  assert(replacements > 0);
  const previous = new Map(["window", "document", key].map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  globalThis[key] = context; globalThis.window = window; globalThis.document = document;
  try { await import(`data:text/javascript;base64,${Buffer.from(code + `\n// ${key}`).toString("base64")}`); }
  finally {
    for (const [name, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  }
  return { workers, instances, status, dispatch(type, persisted) {
    const event = new Event(type); Object.assign(event, { persisted }); window.dispatchEvent(event);
  } };
}

test("publisher opts only the isolated HTML preview into retention and preserves lifecycle ordering", async () => {
  const f = await bootstrap();
  assert.equal(f.workers.length, 10);
  const preview = f.instances.get("PreviewControls");
  assert.deepEqual(preview.options.worker.options, { maxOutputBytes: 64 * 1024 * 1024, retainPreview: true });
  assert.equal(f.workers.filter(worker => worker.options.retainPreview === true).length, 1);
  assert.notEqual(preview.options.worker, f.instances.get("PdfControls").options.worker);
  assert.deepEqual(f.instances.get("SourceDiagnosticsControls").options.worker.options, { maxOutputBytes: 6 * 1024 * 1024 });
  assert.notEqual(preview.options.worker, f.instances.get("SourceRenameControls").options.worker);
  assert.equal(typeof f.instances.get("SourceFolderControls").options.projectCodec.readBookSourceFile, "function");
  assert.notEqual(preview.options.worker, f.instances.get("Controls").options.worker);
  f.dispatch("pagehide", true); assert.equal(preview.suspended, 1);
  f.dispatch("pageshow", true); assert.equal(preview.resumed, 1);
  f.dispatch("pagehide", false); assert.equal(preview.disposed, 1);
  assert(f.workers.every(worker => worker.disposed === 1));
});

test("failed preview startup disposes its owned client without preventing the publisher from loading", async () => {
  const f = await bootstrap(true);
  assert.equal(f.workers.length, 10);
  const previewWorker = f.workers.find(worker => worker.options.retainPreview === true);
  assert(previewWorker, "publisher must request retained previews");
  assert.equal(previewWorker.disposed, 1);
  assert.match(f.status.get("#preview-status").textContent, /unavailable/);
  assert(f.instances.has("PdfControls") && f.instances.has("FontControls") && f.instances.has("SearchControls"));
  f.dispatch("pagehide", false);
  assert(f.workers.every(worker => worker.disposed === 1));
});


test("diagnostic startup failure releases its worker while keeping ordinary publishing usable", async () => {
  const f = await bootstrap(false, true);
  assert.equal(f.workers.length, 10);
  assert.equal(f.workers.at(-1).disposed, 1);
  assert.match(f.status.get("#parser-status").textContent, /unavailable/);
  assert(f.instances.has("Controls") && f.instances.has("PreviewControls") && f.instances.has("LinkControls"));
  f.dispatch("pagehide", false);
  assert(f.workers.every(worker => worker.disposed === 1));
});

test("publisher wires rendered search to the isolated preview with independent source-only worker ownership", async () => {
  const f = await bootstrap(), reader = f.instances.get("ReaderSearchControls"), preview = f.instances.get("PreviewControls");
  assert.deepEqual(reader.options.worker.options, { maxOutputBytes: 32 * 1024 * 1024 });
  assert.notEqual(reader.options.worker, preview.options.worker);
  preview.options.onSearchRequest(); assert.equal(reader.focused, 1);
  const destination = { source: "next.md", path: "next.html", fragment: "section" }, check = () => {};
  assert.equal(reader.options.onNavigate(destination, "current", check), "opened");
  assert.deepEqual(preview.destination, [destination, "current", check]);
  f.dispatch("pagehide", true); assert.equal(reader.suspended, 1);
  f.dispatch("pageshow", true); assert.equal(reader.resumed, 1);
  f.dispatch("pagehide", false); assert.equal(reader.disposed, 1);
  assert(f.workers.every(worker => worker.disposed === 1));
});
test("failed rendered-search startup releases only its owned worker and leaves source and preview usable", async () => {
  const f = await bootstrap(false, false, true);
  const searchWorker = f.workers.find(worker => worker.options.maxOutputBytes === 32 * 1024 * 1024);
  assert.equal(searchWorker.disposed, 1);
  assert.match(f.status.get("#reader-search-status").textContent, /unavailable/);
  assert(f.instances.has("SearchControls") && f.instances.has("PreviewControls") && f.instances.has("Controls"));
  assert.throws(() => f.instances.get("PreviewControls").options.onSearchRequest(), /unavailable/);
  f.dispatch("pagehide", false);
  assert(f.workers.every(worker => worker.disposed === 1));
});
