// Real Node worker + production RPC/export adapter; explicit native-core double.
// This fixture does not load WASM, parse Markdown or claim rendering parity.
import { parentPort, workerData } from "node:worker_threads";
import { withFlowExports } from "../flow_export.mjs";
import { createFlowAdapter, FlowError } from "../flow_session.mjs";
import { installFlowWorker } from "../flow_worker_session.mjs";

const listeners = new Map();
const endpoint = {
  postMessage(message, transfer = []) {
    if (message.ok && message.value?.format && workerData?.corrupt) {
      const value = message.value;
      if (workerData.corrupt === "revision") value.layoutRevision = "999";
      if (workerData.corrupt === "format") {
        value.format = "html";
        value.mimeType = "text/html; charset=utf-8";
      }
      if (workerData.corrupt === "size") {
        value.bytes = new Uint8Array(100);
        transfer = [value.bytes.buffer];
      }
    }
    parentPort.postMessage(message, transfer);
  },
  addEventListener(kind, fn) {
    const listener = (data) => fn({ data });
    listeners.set(fn, listener);
    parentPort.on(kind, listener);
  },
  removeEventListener(kind, fn) {
    parentPort.off(kind, listeners.get(fn));
    listeners.delete(fn);
  },
};
class NativeDouble {
  revision = "9007199254740993";
  layoutRevision = "9007199254740997";
  inventoryReads = 0;
  displayReads = 0;
  constructor(source) {
    this.source = source;
    if (workerData?.legacyInventory) this.assetInventoryJson = undefined;
  }
  assetInventoryJson(revision, layout, offset, limit) {
    this.fence(revision, layout);
    this.inventoryReads++;
    const items = [
      ...(workerData?.image
        ? [{ kind: "image", requestId: "1", destination: "local.png", isResolved: true }] : []),
      ...(workerData?.publicationImages ?? []).map(asset => ({
        kind: "image", requestId: asset.requestId, destination: asset.destination,
        isResolved: asset.isResolved ?? true,
      })),
    ];
    const end = Math.min(offset + limit, items.length);
    return JSON.stringify({ schemaVersion: 1, revision, layoutRevision: layout, offset,
      total: items.length, nextOffset: end < items.length ? end : null, items: items.slice(offset, end) });
  }
  fence(revision, layout = this.layoutRevision) {
    if (revision !== this.revision) throw new FlowError("STALE_REVISION", "native source changed");
    if (layout !== this.layoutRevision)
      throw new FlowError("STALE_LAYOUT", "native layout changed");
  }
  replaceSource(revision, source) {
    this.fence(revision);
    this.source = source;
    this.revision = String(BigInt(this.revision) + 1n);
    this.layoutRevision = String(BigInt(this.layoutRevision) + 1n);
  }
  snapshotJson(revision, layout, offset, limit) {
    this.fence(revision, layout);
    this.displayReads++;
    const items = workerData?.image
      ? [{ kind: "image", requestId: "1", destination: "local.png", isResolved: true }]
      : [];
    const end = Math.min(offset + limit, items.length);
    return JSON.stringify({
      schemaVersion: 1,
      revision,
      layoutRevision: layout,
      offset,
      total: items.length,
      nextOffset: end < items.length ? end : null,
      items: items.slice(offset, end),
    });
  }
  assetBytes(id, revision) {
    this.fence(revision);
    if (id === "1" && workerData?.image) return new Uint8Array([1, 2, 3]);
    const asset = workerData?.publicationImages?.find(item => item.requestId === id);
    return asset?.bytes === undefined ? null : new Uint8Array(asset.bytes);
  }
  free() {}
}
installFlowWorker(endpoint, async (source, options) => {
  const raw = new NativeDouble(source);
  const { font, ...layout } = options;
  const renderer = (format) => async (markdown, settings) => {
    if (workerData?.outputSizes) {
      const counters = new Int32Array(workerData.outputCounters);
      Atomics.add(counters, ["html", "pdf", "epub", "svg"].indexOf(format), 1);
      if (settings.title === "output-size-fixture") {
        return {
          format,
          mimeType: format === "html" ? "text/html; charset=utf-8" : format === "epub"
            ? "application/epub+zip" : "application/pdf",
          bytes: new Uint8Array(workerData.outputSizes[format]),
          diagnostics: [],
        };
      }
    }
    if (workerData?.delayMs)
      await new Promise((resolve) => setTimeout(resolve, workerData.delayMs));
    if (settings.title === "reject-render") throw new Error("explicit renderer rejection");
    if (format === "epub" && settings.author !== undefined && workerData?.epubAuthorSupport === false)
      throw Object.assign(new Error("EPUB author metadata requires matching WASM"), { code: "UNSUPPORTED_WASM_PACKAGE" });
    if (format === "html" && settings.author !== undefined && settings.author !== "" && workerData?.htmlAuthorSupport === false)
      throw Object.assign(new Error("HTML author metadata requires matching WASM"), { code: "UNSUPPORTED_WASM_PACKAGE" });
    if (workerData?.fontEmbeddingSupport === false && settings.fontEmbedding === "full")
      throw Object.assign(new Error("Full font embedding requires matching WASM"), { code: "UNSUPPORTED_WASM_PACKAGE" });
    if (workerData?.typographySupport === false && (settings.optimalPagination || settings.strictPagination
        || settings.microtype === "expansion" || Object.values(settings.typography ?? {}).some(Boolean)
        || settings.htmlFontFormat !== undefined)) {
      throw Object.assign(new Error("Typography requires matching WASM bindings"),
        { code: "UNSUPPORTED_WASM_PACKAGE" });
    }
    if (format === "pdf" && settings.strictPagination && workerData?.paginationFailure) {
      const reason = workerData.paginationFailure;
      throw JSON.stringify({ code: `PAGINATION_${reason.toUpperCase()}`,
        message: `exact page plan refused: ${reason}`, reason });
    }
    return {
      format,
      ...(settings.appearance === undefined || workerData?.appearanceReceipt === "missing" ? {}
        : { appearance: workerData?.appearanceReceipt === "wrong" ? "light" : settings.appearance }),
      mimeType: format === "html" ? "text/html; charset=utf-8" : format === "epub" ? "application/epub+zip"
        : format === "svg" ? "image/svg+xml" : "application/pdf",
      diagnostics: [],
      bytes: new TextEncoder().encode(
        JSON.stringify({
          markdown,
          font: settings.font,
          appearance: settings.appearance,
          title: settings.title,
          author: settings.author,
          customCss: settings.customCss,
          epoch: settings.metadataEpochSeconds,
          running: settings.running,
          typography: settings.typography,
          optimalPagination: settings.optimalPagination,
          strictPagination: settings.strictPagination,
          microtype: settings.microtype,
          htmlFontFormat: settings.htmlFontFormat,
          fontEmbedding: settings.fontEmbedding,
          images: settings.pdfImages.map((image) => [image.destination, [...image.bytes]]),
          ...(workerData?.reportInventory ? {
            inventoryReads: raw.inventoryReads, displayReads: raw.displayReads,
          } : {}),
        }),
      ),
    };
  };
  return withFlowExports(
    createFlowAdapter(raw, layout),
    { html: renderer("html"), pdf: renderer("pdf"), epub: renderer("epub"), svg: renderer("svg") },
    font,
    (expected, offset, limit) => {
      if (typeof raw.assetInventoryJson !== "function")
        throw new FlowError("UNSUPPORTED_WASM_PACKAGE", "Complete image export requires assetInventoryJson; rebuild the matching WASM package.");
      return JSON.parse(raw.assetInventoryJson(expected.revision, expected.layoutRevision, offset, limit));
    },
  );
});
