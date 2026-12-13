// User-initiated export and download. At most one physical export and one Blob
// URL; no synthetic click, auto-save, remote navigation, or innerHTML is used.

import { normalizeFlowExport, validateFlowExportResult } from "../flow_export.mjs";
import { FlowError, validateFlowSourcePolicy } from "../flow_session.mjs";

// Both inputs have passed bounded, deeply owned export admission. New page,
// running-band and asset records are allocated on each read, so reference
// equality would reject unchanged settings and make those downloads unusable.
export function sameOptions(a, b) {
  if (a === b) return true;
  if (a instanceof Uint8Array || b instanceof Uint8Array) {
    return a instanceof Uint8Array && b instanceof Uint8Array
      && a.length === b.length && a.every((value, index) => value === b[index]);
  }
  if (!a || !b || typeof a !== "object" || typeof b !== "object"
      || Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length
    && keys.every(key => Object.hasOwn(b, key) && sameOptions(a[key], b[key]));
}
const same = (a, b) => a?.revision === b?.revision && a?.layoutRevision === b?.layoutRevision;
const samePolicy = (a, b) => a?.profile === b?.profile
  && (a?.smartPunctuation === true) === (b?.smartPunctuation === true);
export function createExportControls({
  html,
  pdf,
  epub = null,
  svg = null,
  download,
  status,
  sourceEditor,
  exportDocument,
  urls = URL,
  readOptions = (format) =>
    format === "pdf" ? { pageNumbers: true, metadataEpochSeconds: 0 } : {},
}) {
  let state = null,
    pending = false,
    disposed = false,
    composing = false,
    finishingComposition = null,
    epoch = 0,
    published = null,
    url = null;
  const available = () =>
    !disposed && !pending && !composing && state?.status === "ready" && state.images?.status !== "loading";
  const actions = Object.entries({ html, pdf, epub, svg }).filter(([, button]) => button);
  const buttons = () => {
    const disabled = !available();
    for (const [, button] of actions) button.disabled = disabled;
  };
  function revoke() {
    download.hidden = true;
    download.removeAttribute("href");
    download.removeAttribute("download");
    published = null;
    if (url !== null) {
      const previous = url;
      url = null;
      urls.revokeObjectURL(previous);
    }
  }
  function invalidate(message = "Document changed; prepare a fresh export.") {
    epoch++;
    revoke();
    if (!disposed) status.textContent = message;
    buttons();
  }
  async function prepare(format) {
    if (!available()) return;
    const source = sourceEditor.value,
      expected = { ...state.frame },
      sourcePolicy = { profile: state.profile, smartPunctuation: state.smartPunctuation === true },
      ticket = epoch;
    revoke();
    pending = true;
    buttons();
    status.textContent = `Preparing ${format.toUpperCase()} in the worker. Editing remains available.`;
    try {
      // Capture and validate the complete applied settings in the click task.
      // Caller mutations and unapplied form text cannot change an in-flight job.
      const [, options] = normalizeFlowExport(format, readOptions(format), expected);
      const result = await exportDocument(format, options, source);
      if (
        disposed ||
        epoch !== ticket ||
        sourceEditor.value !== source ||
        !same(expected, state?.frame) || !samePolicy(sourcePolicy, state)
      ) {
        throw new FlowError("STALE_REVISION", "document changed before download publication");
      }
      const [, currentOptions] = normalizeFlowExport(format, readOptions(format), expected);
      if (!sameOptions(options, currentOptions))
        throw new FlowError("STALE_OPTIONS", "publishing settings changed during export");
      validateFlowSourcePolicy(result, sourcePolicy.profile, sourcePolicy.smartPunctuation);
      validateFlowExportResult(result, expected, options.maxOutputBytes, options, sourcePolicy.smartPunctuation);
      if (result.format !== format)
        throw new FlowError("INVALID_WASM_RESPONSE", "unexpected export format");
      const blob = new Blob([result.bytes], { type: result.mimeType });
      url = urls.createObjectURL(blob);
      published = { source, token: expected, epoch: ticket, format, options, sourcePolicy };
      download.href = url;
      download.download = `document.${format}`;
      const label = result.pdfA === "2b" ? "PDF/A-2b" : format.toUpperCase();
      download.textContent = `Download ${label} (${result.bytes.length.toLocaleString()} bytes)`;
      download.hidden = false;
      const first = result.diagnostics[0];
      status.textContent =
        `Prepared source ${result.revision}. ${result.assetCount} embedded asset payloads; ${result.diagnostics.length} renderer diagnostics.` +
        (first
          ? ` First ${first.severity}: ${first.message}`
          : " Click Download to save the document.");
    } catch (error) {
      if (!disposed && epoch === ticket) {
        revoke();
        status.textContent = `${typeof error?.code === "string" ? error.code : "EXPORT_FAILED"}: ${error instanceof Error ? error.message : "export failed"}. Source remains in the editor.`;
      }
    } finally {
      pending = false;
      buttons();
    }
  }
  const handlers = actions.map(([format, button]) => ({
    button, run: () => { void prepare(format); },
  }));
  const onInput = () => invalidate();
  const onCompositionStart = () => {
    if (finishingComposition !== null) clearTimeout(finishingComposition);
    finishingComposition = null;
    composing = true;
    invalidate("Finish text composition before preparing a publication.");
  };
  const onCompositionEnd = () => {
    if (finishingComposition !== null) clearTimeout(finishingComposition);
    // Some editors send the final input after compositionend. Keep source
    // ownership through that input turn before admitting another publication.
    composing = true;
    const timer = setTimeout(() => {
      if (disposed || finishingComposition !== timer) return;
      finishingComposition = null;
      composing = false;
      buttons();
    }, 0);
    finishingComposition = timer;
  };
  const onDownload = (event) => {
    if (
      disposed ||
      composing ||
      !published ||
      published.epoch !== epoch ||
      sourceEditor.value !== published.source ||
      state?.images?.status === "loading" ||
      !same(published.token, state?.frame) ||
      !samePolicy(published.sourcePolicy, state) ||
      ["idle", "disposed", "error"].includes(state?.status)
    ) {
      event.preventDefault();
      invalidate("The prepared download is stale; prepare it again.");
      return;
    }
    try {
      const [, options] = normalizeFlowExport(
        published.format,
        readOptions(published.format),
        published.token,
      );
      if (!sameOptions(options, published.options))
        throw new FlowError("STALE_OPTIONS", "publishing settings changed");
    } catch {
      event.preventDefault();
      invalidate("Publishing settings changed or are unapplied; prepare a fresh export.");
    }
  };
  for (const { button, run } of handlers) button.addEventListener("click", run);
  sourceEditor.addEventListener("input", onInput);
  sourceEditor.addEventListener("compositionstart", onCompositionStart);
  sourceEditor.addEventListener("compositionend", onCompositionEnd);
  download.addEventListener("click", onDownload);
  revoke();
  buttons();
  return Object.freeze({
    update(next) {
      if (disposed) return;
      const changed =
        state &&
        (!same(state.frame, next.frame) || !samePolicy(state, next) || ["idle", "disposed", "error"].includes(next.status)
          || (next.images?.status === "loading" && state.images?.status !== "loading"));
      state = next;
      if (changed) invalidate(next.images?.status === "loading"
        ? "Selected images are still loading; prepare a fresh export after they finish."
        : undefined);
      buttons();
    },
    invalidate,
    dispose() {
      if (disposed) return;
      disposed = true;
      epoch++;
      if (finishingComposition !== null) clearTimeout(finishingComposition);
      finishingComposition = null;
      revoke();
      buttons();
      for (const { button, run } of handlers) button.removeEventListener("click", run);
      sourceEditor.removeEventListener("input", onInput);
      sourceEditor.removeEventListener("compositionstart", onCompositionStart);
      sourceEditor.removeEventListener("compositionend", onCompositionEnd);
      download.removeEventListener("click", onDownload);
    },
  });
}
