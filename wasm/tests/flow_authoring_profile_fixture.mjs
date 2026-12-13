// Explicit native binding/renderer doubles for JS ownership and protocol tests.
// These do not parse Markdown, shape text, or claim generated-WASM parity.
import { isMainThread, parentPort, workerData } from "node:worker_threads";
import { createFlowAdapter } from "../flow_session.mjs";
import { withFlowExports } from "../flow_export.mjs";
import { installFlowWorker } from "../flow_worker_session.mjs";

export class NativeFlowFixture {
  static calls = [];
  static instances = [];
  revision = "1";
  layoutRevision = "1";
  smartPunctuation = false;
  frees = 0;
  constructor(source, font, width, body, code, leading) {
    this.source = source;
    this.creation = [source, font, width, body, code, leading];
    NativeFlowFixture.calls.push(["legacy", ...this.creation]);
    NativeFlowFixture.instances.push(this);
  }
  static withProfile(source, font, width, body, code, leading, profile) {
    const value = new this(source, font, width, body, code, leading);
    NativeFlowFixture.calls.pop();
    NativeFlowFixture.calls.push(["profile", ...value.creation, profile]);
    value.profile = profile;
    return value;
  }
  static withSourceOptions(source, font, width, body, code, leading, profile, smartPunctuation) {
    const value = new this(source, font, width, body, code, leading);
    NativeFlowFixture.calls.pop();
    NativeFlowFixture.calls.push(["source-options", ...value.creation, profile, smartPunctuation]);
    value.profile = profile;
    value.smartPunctuation = smartPunctuation;
    return value;
  }
  header() {
    return { schemaVersion: 1, revision: this.revision, layoutRevision: this.layoutRevision,
      ...(this.profile === undefined ? {} : { profile: this.profile }),
      ...(this.smartPunctuation ? { smartPunctuation: true } : {}), ...this.headerOverride };
  }
  page(offset, limit, key, items) {
    const end = Math.min(offset + limit, items.length);
    return JSON.stringify({ ...this.header(), offset, total: items.length,
      nextOffset: end < items.length ? end : null, [key]: items.slice(offset, end) });
  }
  snapshotJson(_revision, _layout, offset, limit) {
    return this.page(offset, limit, "items", [{ kind: "text", index: 0,
      text: this.source + "x".repeat(2048) }]);
  }
  readingJson(_revision, _layout, offset, limit) {
    return this.page(offset, limit, "nodes", []);
  }
  pendingAssetsJson(_revision, offset, limit) {
    return this.page(offset, limit, "requests", []);
  }
  assetInventoryJson(_revision, _layout, offset, limit) {
    const page = JSON.parse(this.page(offset, limit, "items", []));
    return JSON.stringify({ ...page, ...this.inventoryOverride });
  }
  hitTestJson() { return JSON.stringify({ ...this.header(), hit: null, linkTarget: null }); }
  selectItemJson() {
    return JSON.stringify({ ...this.header(), itemIndex: 0, coordinateSpace: "fragment-utf16",
      text: this.source, rectangles: [] });
  }
  replaceSource(_revision, source) {
    this.source = source;
    this.revision = String(BigInt(this.revision) + 1n);
    this.layoutRevision = String(BigInt(this.layoutRevision) + 1n);
  }
  editUtf16(revision, start, end, text) {
    this.replaceSource(revision, this.source.slice(0, start) + text + this.source.slice(end));
  }
  reflow() { this.layoutRevision = String(BigInt(this.layoutRevision) + 1n); }
  reloadAssets() { this.replaceSource(this.revision, this.source); }
  free() { this.frees++; }
}

export const renderCalls = [];
const mime = { html: "text/html; charset=utf-8", pdf: "application/pdf",
  epub: "application/epub+zip", svg: "image/svg+xml" };
function renderer(format) {
  return async (source, options) => {
    renderCalls.push({ format, source, options });
    return { format, mimeType: mime[format], diagnostics: [],
      ...(options.profile === undefined ? {} : { profile: options.profile }),
      ...(options.smartPunctuation ? { smartPunctuation: true } : {}),
      bytes: new TextEncoder().encode(JSON.stringify({ source, options })) };
  };
}
export const renderHtml = renderer("html"), renderPdf = renderer("pdf"),
  renderEpub = renderer("epub"), renderSvg = renderer("svg");

export async function verifyPdf(source, options) {
  renderCalls.push({ format: "pdf-verification", source, options });
  return { schema_version: "1", target: "pdf", page_count: 1,
    digest: "fnv1a64:0123456789abcdef", verdict: "clean", findings: [],
    anchors: { resolved: 0, unresolved: [] },
    pages: [{ number: 1, runs: [{ text: source, kind: "body", x: 0, y: 0, size: 12 }] }],
    ...(options.profile === undefined ? {} : { profile: options.profile }),
    ...(options.smartPunctuation ? { smartPunctuation: true } : {}) };
}

if (!isMainThread) {
  const listeners = new Map();
  const endpoint = {
    postMessage(message, transfer = []) {
      if (message.ok && message.value && typeof message.value === "object") {
        const value = message.value;
        let target;
        if ("supportsViewport" in value && workerData?.corruptCreate) target = value;
        else if (workerData?.corruptRead && (value.kind === "full" || value.kind === "delta")) target = value.page;
        else if (workerData?.corruptExport && value.format) target = value;
        else if (workerData?.corruptExport && Array.isArray(value)) target = value[0];
        if (target) {
          const corruption = workerData.corruptCreate ?? workerData.corruptRead ?? workerData.corruptExport;
          if (corruption === "missing") delete target.profile;
          else target.profile = corruption;
        }
        const punctuation = workerData?.punctuationCorruption;
        let punctuationTarget;
        if (punctuation?.at === "create" && "supportsViewport" in value) punctuationTarget = value;
        else if (punctuation?.at === "read" && (value.kind === "full" || value.kind === "delta")) punctuationTarget = value.page;
        else if (punctuation?.at === "export" && value.format && value.format !== "pdf-verification") punctuationTarget = value;
        else if (punctuation?.at === "export" && Array.isArray(value)) punctuationTarget = value[0];
        else if (punctuation?.at === "verify" && value.format === "pdf-verification") punctuationTarget = value;
        if (punctuationTarget) {
          if (punctuation.value === "missing") delete punctuationTarget.smartPunctuation;
          else punctuationTarget.smartPunctuation = punctuation.value;
        }
      }
      parentPort.postMessage(message, transfer);
    },
    addEventListener(kind, listener) {
      const fn = data => listener({ data });
      listeners.set(listener, fn); parentPort.on(kind, fn);
    },
    removeEventListener(kind, listener) {
      parentPort.off(kind, listeners.get(listener)); listeners.delete(listener);
    },
  };
  installFlowWorker(endpoint, async (source, options) => {
    const { font, profile, smartPunctuation, ...layout } = options;
    const args = [source, font, layout.viewportWidth, layout.bodySize, layout.codeSize, layout.lineHeight];
    const selected = workerData?.legacyNative ? undefined : profile;
    const selectedPunctuation = !workerData?.legacyNative && smartPunctuation === true;
    const raw = selectedPunctuation ? NativeFlowFixture.withSourceOptions(...args, selected, true)
      : selected === undefined ? new NativeFlowFixture(...args)
      : NativeFlowFixture.withProfile(...args, selected);
    return withFlowExports(createFlowAdapter(raw, layout, selected, selectedPunctuation),
      { html: renderHtml, pdf: renderPdf, epub: renderEpub, svg: renderSvg, verifyPdf }, font,
      (expected, offset, limit) => JSON.parse(raw.assetInventoryJson(
        expected.revision, expected.layoutRevision, offset, limit)));
  });
}
