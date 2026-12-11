// Worker transport only. The entrypoint injects the real Rust/WASM book API.
import { BOOK_LINK_REPORT_MAX_BYTES, bookAppearanceReceipt, bookAuthoringProfileReceipt, bookFontEmbeddingReceipt, bookSmartPunctuationReceipt, bookLinkOptions, bookTextBytes, prepareBookInput, parseBookChapterPreview, validateBookLinkReportBytes } from "./book_session.mjs";
import { createRetainedBook } from "./book_retained.mjs";
import { bookRenderDiagnosticsReceipt } from "./book_render_diagnostics.mjs";
import { BOOK_SOURCE_DIAGNOSTICS_MAX_BYTES } from "./book_source_diagnostics.mjs";
import { bookInspectionOptions } from "./book_inspection.mjs";
import { BOOK_SOURCE_RENAME_MAX_BYTES, prepareBookSourceRename, parseBookSourceRename } from "./book_source_rename.mjs";
import { BOOK_PDF_VERIFICATION_MAX_BYTES, parseBookPdfVerificationReport } from "./book_pdf_verification.mjs";
import { BOOK_SEARCH_INDEX_MAX_BYTES, parseBookSearchIndex } from "./book_search_index.mjs";
export { createRetainedBook } from "./book_retained.mjs";

const LIMIT = 128 * 1024 * 1024;
const FONT_COLLECTION_LIMIT = 32 * 1024 * 1024;
const FONT_COLLECTION_FORMAT = "font-collection";
const retainedFormats = new Set(["pdf", "epub", "site", "preview", "chapter-preview", "pdf-verification"]);
const sourceFormats = new Set(["links", "diagnostics", "source-rename", "search-index"]);
const fontFormats = new Set(["epub", "site", "preview", "chapter-preview"]);
const formats = Object.freeze({
  pdf: ["renderBookPdf", "application/pdf", "pdf"],
  epub: ["renderBookEpub", "application/epub+zip", "epub"],
  site: ["renderBookSite", "application/zip", "zip"],
  preview: ["renderBookPreview", "application/json", "json"],
  "chapter-preview": ["renderBookSelectedPreview", "application/json", "json"],
  inspection: ["inspectBook", "application/json", "json"],
  links: ["checkBookLinks", "application/json", "json"],
  diagnostics: ["checkBookSourceDiagnostics", "application/json", "json"],
  "search-index": ["buildBookSearchIndex", "application/json", "json"],
  "pdf-verification": ["verifyBookPdf", "application/json", "json"],
  "source-rename": ["renameBookSource", "application/json", "json"],
  [FONT_COLLECTION_FORMAT]: ["extractFontCollectionFace", "font/sfnt", "sfnt"],
});
export const bookError = (code, message) => Object.assign(new Error(message), { code });
function formatInfo(format) {
  if (!Object.hasOwn(formats, format))
    throw bookError("INVALID_FORMAT", "Choose pdf, epub, site, preview, chapter-preview, inspection, links, diagnostics, search-index or pdf-verification.");
  return formats[format];
}

function renameSelection(format, value) {
  if (format !== "source-rename") {
    if (value !== undefined) throw bookError("INVALID_OPTIONS", "sourceRename requires the source-rename operation.");
    return undefined;
  }
  const data = deltaRecord(value, ["oldPath", "newPath"]);
  return { oldPath: data.oldPath, newPath: data.newPath };
}
function sourceOutputLimit(format, maximum) {
  if (format === "search-index") return Math.min(maximum, BOOK_SEARCH_INDEX_MAX_BYTES);
  if (format === "pdf-verification") return Math.min(maximum, BOOK_PDF_VERIFICATION_MAX_BYTES);
  if (!sourceFormats.has(format)) return maximum;
  return Math.min(maximum, format === "source-rename" ? BOOK_SOURCE_RENAME_MAX_BYTES
    : format === "diagnostics" ? BOOK_SOURCE_DIAGNOSTICS_MAX_BYTES : BOOK_LINK_REPORT_MAX_BYTES);
}

// These identities come from an owned source capture, never a worker reply.
// Keep them separate from request containers exposed to custom postMessage
// adapters so a response cannot silently verify a different book or source size.
function pdfVerificationCapture(files, includes) {
  return {
    paths: files.map(file => file.path),
    sourceLength: [...files, ...includes].reduce((size, file) => size + bookTextBytes(file.source), 0),
  };
}
function checkedSearchIndex(result, expected) {
  if (result.sourceLength !== expected.sourceLength)
    throw bookError("WORKER_PROTOCOL_ERROR", "Book search replied for a different source size.");
  return parseBookSearchIndex(result.bytes, expected.paths);
}
function checkedPdfVerification(result, expected) {
  if (result.sourceLength !== expected.sourceLength)
    throw bookError("WORKER_PROTOCOL_ERROR", "PDF verification replied for a different source size.");
  parseBookPdfVerificationReport(result.bytes, expected.paths);
}

// Selection is an operation argument, not a presentation option or retained
// source identity. Validate it independently on both sides of the worker.
function chapterSelection(format, value, count = 4096) {
  if (format !== "chapter-preview") {
    if (value !== undefined) throw bookError("INVALID_OPTIONS", "selectedChapter requires chapter-preview format.");
    return undefined;
  }
  const selected = value === undefined ? 0 : value;
  if (!Number.isInteger(selected) || selected < 0 || selected >= count)
    throw bookError("INVALID_CHAPTER_INDEX", "Choose a chapter in the current book.");
  return selected === 0 ? 0 : selected;
}
function checkedChapterPreview(result, selected, count) {
  if (!["native-chapter", "site-fallback"].includes(result.previewMode))
    throw bookError("WORKER_PROTOCOL_ERROR", "Invalid chapter-preview capability receipt.");
  parseBookChapterPreview(result.bytes, selected, count);
}

function checkedOutput(bytes, sourceLength, maximum) {
  if (
    !(bytes instanceof Uint8Array) ||
    Object.prototype.toString.call(bytes.buffer) !== "[object ArrayBuffer]" ||
    !Number.isSafeInteger(sourceLength) ||
    sourceLength < 0 ||
    sourceLength > 64 * 1024 * 1024
  ) {
    throw bookError("WORKER_PROTOCOL_ERROR", "Invalid book output envelope.");
  }
  if (bytes.byteLength === 0 || bytes.byteLength > maximum)
    throw bookError("OUTPUT_LIMIT", "Book output is empty or exceeds the output byte limit.");
}

function checkedLinkAllowance(bytes, format) {
  if (format !== "links" || bytes.byteLength <= 4 * 1024 * 1024) return;
  try { validateBookLinkReportBytes(bytes); }
  catch {
    throw bookError("OUTPUT_LIMIT", "Book link output exceeds the base report limit without valid, separately bounded source metadata.");
  }
}

// Collection extraction is a separate, data-only worker operation. It never
// constructs a book or grants access to a chapter, image, URL or retained font.
const collectionBufferLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get;
function collectionViewField(value, field) {
  try { return Object.getOwnPropertyDescriptor(DataView.prototype, field).get.call(value); }
  catch { return Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), field).get.call(value); }
}
function prepareFontCollection(bytes, faceIndex) {
  if (!Number.isInteger(faceIndex) || faceIndex < 0 || faceIndex >= 1024)
    throw bookError("FONT_COLLECTION_FACE_INDEX", "Choose a zero-based collection face index from 0 through 1023.");
  let view;
  try {
    const isView = ArrayBuffer.isView(bytes);
    const buffer = isView ? collectionViewField(bytes, "buffer") : bytes;
    const length = collectionBufferLength.call(buffer);
    view = new Uint8Array(buffer, isView ? collectionViewField(bytes, "byteOffset") : 0,
      isView ? collectionViewField(bytes, "byteLength") : length);
  } catch {
    throw bookError("INVALID_FONT_BYTES", "Font collection bytes need an attached, unshared ArrayBuffer or byte view.");
  }
  if (!view.length || view.length > FONT_COLLECTION_LIMIT)
    throw bookError("FONT_COLLECTION_LIMIT", "A font collection must contain 1 byte through 32 MiB.");
  return { fontBytes: new Uint8Array(view), faceIndex: faceIndex === 0 ? 0 : faceIndex };
}

function checkedFontFace(data, faceIndex, sourceLength, maximum) {
  if (data.faceIndex !== faceIndex || data.sourceLength !== sourceLength
      || !Number.isInteger(data.faceCount) || data.faceCount < 1 || data.faceCount > 1024
      || faceIndex >= data.faceCount)
    throw bookError("WORKER_PROTOCOL_ERROR", "Font worker replied for a different collection face.");
  checkedOutput(data.bytes, data.sourceLength, Math.min(maximum, FONT_COLLECTION_LIMIT));
  const bytes = data.bytes;
  if (bytes.length < 12 || !((bytes[0] === 0 && bytes[1] === 1 && bytes[2] === 0 && bytes[3] === 0)
      || String.fromCharCode(...bytes.subarray(0, 4)) === "OTTO"
      || String.fromCharCode(...bytes.subarray(0, 4)) === "true"))
    throw bookError("WORKER_PROTOCOL_ERROR", "Font worker did not return a standalone TrueType or OpenType face.");
}
// Private scalar policy, independent of option containers passed to host
// postMessage adapters. A worker must acknowledge it even when the first
// retained export is EPUB/preview and PDF is requested later by a source delta.
function archivalPolicy(options) {
  return options.pdfA === "2b"
    ? Object.freeze({ pdfA: "2b", pdfAStrict: options.pdfAStrict }) : null;
}
function diagnostic(error) {
  // Rust bindings may throw structured JSON strings; preserve the reason code,
  // not an unbounded engine dump or a raw source document.
  if (typeof error === "string" && error.length <= 4096) {
    try {
      error = JSON.parse(error);
    } catch {
      error = null;
    }
  }
  try {
    const code = error?.code,
      message = error?.message;
    return {
      code: typeof code === "string" ? code.slice(0, 80) : "BOOK_ERROR",
      message: typeof message === "string" ? message.slice(0, 2048) : "Book rendering failed.",
    };
  } catch {
    return { code: "BOOK_ERROR", message: "Book rendering failed." };
  }
}

// Source-only worker transport admission. This revision names a successful
// worker input capture, NOT the native BookSession's u32 source revision.
function deltaRecord(value, keys) {
  const invalid = () => bookError("INVALID_BOOK_SOURCE_DELTA",
    "Source deltas need plain data records with only the documented fields.");
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) throw invalid();
  const own = Reflect.ownKeys(value);
  if (own.length !== keys.length || own.some(key => !keys.includes(key))) throw invalid();
  const result = {};
  for (const key of keys) {
    const field = Object.getOwnPropertyDescriptor(value, key);
    if (!field || !Object.hasOwn(field, "value")) throw invalid();
    result[key] = field.value;
  }
  return result;
}

/** Snapshot only changed chapter/include strings, with no asset/options access.
 * Empty changes re-export the captured book in another supported format.
 * Membership, order, settings and resource authority cannot change here.
 */
function prepareBookSourceUpdate(files, options) {
  const { expectedRevision } = deltaRecord(options, ["expectedRevision"]);
  if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 1) {
    throw bookError("INVALID_BOOK_SOURCE_DELTA", "Use a positive retainedInputRevision from this worker.");
  }
  const count = Array.isArray(files) ? Object.getOwnPropertyDescriptor(files, "length")?.value : -1;
  if (!Number.isInteger(count) || count < 0 || count > 4096) {
    throw bookError("INVALID_BOOK_SOURCE_DELTA", "Use at most 4096 source changes.");
  }
  const owned = [], seen = new Set();
  for (let index = 0; index < count; index++) {
    const field = Object.getOwnPropertyDescriptor(files, String(index));
    if (!field || !Object.hasOwn(field, "value")) {
      throw bookError("INVALID_BOOK_SOURCE_DELTA", "Source changes must not contain holes or accessors.");
    }
    const file = deltaRecord(field.value, ["path", "source"]);
    if (typeof file.path !== "string" || typeof file.source !== "string") {
      throw bookError("INVALID_BOOK_SOURCE_DELTA", "Source changes need string path and source fields.");
    }
    if (seen.has(file.path)) throw bookError("DUPLICATE_BOOK_SOURCE", "Change each source path at most once.");
    seen.add(file.path);
    owned.push(file);
  }
  // Reuse the same UTF-8/count/aggregate policy as full book admission.
  if (owned.length) prepareBookInput(owned);
  return { expectedRevision, files: owned };
}

/** Worker-private reconstruction from an already admitted successful capture.
 * Validate the COMPLETE resulting source budget before invoking native code.
 * Resource arrays are owned by this worker and reused, never sent by the patch.
 * The old source capture is not mutated, even if validation or rendering fails.
 */
export function applyBookSourceUpdate(input, value) {
  const update = deltaRecord(value, ["expectedRevision", "files"]);
  const prepared = prepareBookSourceUpdate(update.files, { expectedRevision: update.expectedRevision });
  const known = new Set([...input.files, ...input.options.includeSources].map(file => file.path));
  for (const file of prepared.files) {
    if (!known.has(file.path)) {
      throw bookError("UNKNOWN_BOOK_SOURCE", "Source deltas must use exact paths from the retained capture; use render() to replace the source set.");
    }
  }
  const changes = new Map(prepared.files.map(file => [file.path, file.source]));
  const replace = files => files.map(file => ({ path: file.path,
    source: changes.has(file.path) ? changes.get(file.path) : file.source }));
  // Already-admitted assets need neither reauthorization nor a second copy.
  // Presentation options still pass the shared normalizer; only bytes are reused.
  const next = prepareBookInput(replace(input.files), { ...input.options,
    includeSources: replace(input.options.includeSources), images: [], fontAssets: [] });
  next.options.images = input.options.images;
  next.options.fontAssets = input.options.fontAssets;
  return next;
}


// Immutable strings may be shared, but mutable input containers must not escape
// into the idle cache through a Worker-compatible embedding's postMessage hook.
function captureSources(input) {
  const copy = files => files.map(({ path, source }) => ({ path, source }));
  return { files: copy(input.files), includeSources: copy(input.options.includeSources) };
}
function updateCapturedSources(before, changes) {
  const values = new Map(changes.map(file => [file.path, file.source]));
  const apply = files => files.map(file => ({ path: file.path,
    source: values.has(file.path) ? values.get(file.path) : file.source }));
  return { files: apply(before.files), includeSources: apply(before.includeSources) };
}
function prepareSourceCapture(files, options) {
  const keys = options && Object.hasOwn(options, "includeSources")
    ? ["expectedRevision", "includeSources"] : ["expectedRevision"];
  const value = deltaRecord(options, keys);
  const { expectedRevision } = prepareBookSourceUpdate([], { expectedRevision: value.expectedRevision });
  // The complete next source set is admitted before comparing to the idle
  // baseline. This path has no image, font or presentation-option access.
  const input = prepareBookInput(files, { includeSources: value.includeSources ?? [] });
  return { expectedRevision, sources: captureSources(input) };
}
// Complete source-only replacement is explicit: omitting includeSources revokes
// all previous include resources, while images/fonts/settings remain unchanged.
function prepareBookSourceSet(files, options) {
  const { expectedRevision, sources } = prepareSourceCapture(files, options);
  const paths = new Set();
  for (const file of [...sources.files, ...sources.includeSources]) {
    if (paths.has(file.path))
      throw bookError("DUPLICATE_BOOK_SOURCE", "Use each source path once across chapters and includes.");
    paths.add(file.path);
  }
  return { expectedRevision, ...sources };
}

/** Rebuild the entire source collection without retransferring authorized assets.
 * This admits the complete aggregate budget and retained include policy before
 * native replacement. Never mutate the previous successful source capture.
 */
export function applyBookSourceSet(input, value) {
  const replacement = deltaRecord(value, ["expectedRevision", "files", "includeSources"]);
  const prepared = prepareBookSourceSet(replacement.files, {
    expectedRevision: replacement.expectedRevision, includeSources: replacement.includeSources,
  });
  const next = prepareBookInput(prepared.files, { ...input.options,
    includeSources: prepared.includeSources, images: [], fontAssets: [] });
  next.options.images = input.options.images;
  next.options.fontAssets = input.options.fontAssets;
  return next;
}

function sourceChanges(before, after) {
  const changes = [];
  for (const key of ["files", "includeSources"]) {
    const old = before[key], next = after[key];
    if (old.length !== next.length || next.some((file, i) => file.path !== old[i].path)) {
      throw bookError("BOOK_SOURCE_SET_CHANGED", "Source membership or order changed; render the complete snapshot instead.");
    }
    for (let i = 0; i < next.length; i++) if (next[i].source !== old[i].source) changes.push(next[i]);
  }
  return changes;
}

/** One worker per export. Cancellation terminates synchronous Rust work, not
 * merely its Promise. Optional retention shares one idle native book across
 * publishing formats; the default remains one-shot. Nothing is queued.
 */
export function createBookWorkerClient({
  workerFactory,
  timeoutMs = 120000,
  maxOutputBytes = LIMIT,
  retainPreview = false,
  retainBook = false,
  idleTimeoutMs = 30000,
} = {}) {
  if (
    typeof workerFactory !== "function" ||
    !Number.isInteger(timeoutMs) ||
    timeoutMs < 1 ||
    timeoutMs > 600000 ||
    !Number.isInteger(maxOutputBytes) ||
    maxOutputBytes < 1 ||
    maxOutputBytes > LIMIT ||
    typeof retainPreview !== "boolean" || typeof retainBook !== "boolean" ||
    !Number.isInteger(idleTimeoutMs) || idleTimeoutMs < 1 || idleTimeoutMs > 600000
  ) {
    throw bookError("INVALID_OPTIONS", "Invalid worker factory, timeout or output limit.");
  }
  let disposed = false,
    active = null,
    idle = null,
    serial = 0;
  const alive = () => {
    if (disposed) throw bookError("SESSION_DISPOSED", "Book worker is disposed.");
  };
  function terminate(worker) {
    try {
      const result = worker?.terminate();
      if (result && typeof result.catch === "function") result.catch(() => {});
    } catch { /* Cleanup cannot prevent settlement. */ }
  }
  function takeIdle() {
    const entry = idle;
    if (!entry) return null;
    idle = null;
    clearTimeout(entry.timer);
    for (const kind of ["message", "error", "messageerror"]) {
      try { entry.worker.removeEventListener(kind, entry.failed); }
      catch { terminate(entry.worker); return null; }
    }
    return entry.worker;
  }
  function releaseIdle() { terminate(takeIdle()); }
  function keepIdle(worker, format, inputRevision, sources, archive, fontEmbedding, authoringProfile, smartPunctuation, appearance) {
    if (disposed || active || idle) { terminate(worker); return; }
    const entry = { worker, format, inputRevision, sources, archive, fontEmbedding, authoringProfile, smartPunctuation, appearance, timer: null, failed: null };
    entry.failed = () => { if (idle === entry) releaseIdle(); };
    idle = entry;
    try {
      entry.timer = setTimeout(entry.failed, idleTimeoutMs);
      // Do not keep a Node embedding alive solely to expire a warm cache.
      entry.timer?.unref?.();
      for (const kind of ["message", "error", "messageerror"]) {
        worker.addEventListener(kind, entry.failed);
        if (idle !== entry) return;
      }
    } catch { if (idle === entry) releaseIdle(); }
  }
  function cancelPending() {
    if (active)
      active.finish(bookError("EXPORT_CANCELLED", "Book export cancelled; source is unchanged."));
  }
  function cancel() {
    cancelPending();
    releaseIdle();
  }
  async function run(files, format, options = {}, { signal, selectedChapter, sourceRename } = {}, sourceOnly = false) {
    alive();
    if (active) throw bookError("BOOK_BUSY", "A book export is already running.");
    const [, mimeType, extension] = formatInfo(format);
    const extractingFont = format === FONT_COLLECTION_FORMAT;
    const selected = chapterSelection(format, selectedChapter);
    const rename = renameSelection(format, sourceRename);
    // Full links requests remain source-only and one-shot. Only an explicit
    // revision-fenced delta may check the already-authorized publication.
    const retainingBook = retainBook && (retainedFormats.has(format)
      || (format === "links" && sourceOnly));
    const retainingPreview = !retainingBook && retainPreview && ["preview", "chapter-preview"].includes(format);
    const retaining = retainingBook || retainingPreview;
    if (sourceOnly && !retaining)
      throw bookError("UNSUPPORTED_BOOK_SOURCE_DELTA", "Source deltas require a retained book or retained preview in this format.");
    if (
      signal !== undefined &&
      (signal === null ||
        typeof signal.aborted !== "boolean" ||
        typeof signal.addEventListener !== "function" ||
        typeof signal.removeEventListener !== "function")
    ) {
      throw bookError("INVALID_OPTIONS", "signal must be an AbortSignal.");
    }
    if (signal?.aborted)
      throw bookError("EXPORT_CANCELLED", "Book export cancelled before starting.");
    const id = ++serial;
    return new Promise((resolve, reject) => {
      let worker = null,
        timer = null,
        settled = false,
        retired = false,
        inputRevision = null,
        sources = null,
        archive = null,
        fontEmbedding,
        authoringProfile,
        smartPunctuation,
        appearance,
        chapterCount = null,
        collectionIndex = null,
        collectionBytes = null,
        verificationCapture = null,
        searchCapture = null,
        renameCapture = null,
        renameSourceLength = null;
      const onAbort = () =>
        finish(bookError("EXPORT_CANCELLED", "Book export cancelled; source is unchanged."));
      function retireWorker(keep = false) {
        if (!worker || retired) return;
        retired = true;
        let detached = true;
        for (const [kind, listener] of [
          ["message", onMessage],
          ["error", onError],
          ["messageerror", onError],
        ]) {
          try {
            worker.removeEventListener(kind, listener);
          } catch {
            detached = false;
            /* Attempt every detach even when a host adapter fails. */
          }
        }
        if (keep && detached && !disposed) keepIdle(worker, format, inputRevision, sources, archive, fontEmbedding, authoringProfile, smartPunctuation, appearance);
        else terminate(worker);
      }
      function finish(error, result, failed = error !== null) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (active?.id === id) active = null;
        try {
          signal?.removeEventListener("abort", onAbort);
        } catch {
          /* A signal adapter cannot retain the active export slot. */
        }
        retireWorker(!failed && retaining);
        if (failed) reject(error);
        else resolve(result);
      }
      function onError(event) {
        try {
          event.preventDefault?.();
        } catch {
          /* Still report the failure. */
        }
        finish(
          bookError(
            "WORKER_FAILED",
            "Book worker could not load or execute. Rebuild the matching WASM package and retry.",
          ),
        );
      }
      function onMessage(event) {
        if (settled) return;
        const data = event.data;
        try {
          if (!data || data.schemaVersion !== 1 || data.id !== id || data.format !== format) {
            throw bookError("WORKER_PROTOCOL_ERROR", "Book worker replied for a different export.");
          }
          if (data.error) {
            const detail = diagnostic(data.error);
            if (extractingFont && detail.code === "INVALID_FORMAT")
              throw bookError("UNSUPPORTED_WASM_PACKAGE", "Font collections require the matching renderer and book worker package.");
            if (format === "pdf-verification" && detail.code === "INVALID_FORMAT")
              throw bookError("UNSUPPORTED_BOOK_PDF_VERIFICATION", "Book PDF verification requires the matching renderer and book worker package.");
            throw bookError(detail.code, detail.message);
          }
          if (extractingFont) {
            checkedFontFace(data, collectionIndex, collectionBytes, maxOutputBytes);
            finish(null, Object.freeze({ bytes: new Uint8Array(data.bytes),
              faceIndex: collectionIndex, faceCount: data.faceCount }));
            return;
          }
          if (retainingBook && data.retainedBook !== true)
            throw bookError("WORKER_PROTOCOL_ERROR", "Rebuild the matching book worker for retained publications.");
          if (retainingPreview && data.retainedPreview !== true)
            throw bookError("WORKER_PROTOCOL_ERROR", "Rebuild the matching book worker for retained previews.");
          if (data.retainedInputRevision !== undefined) {
            if (!retaining || data.retainedInputRevision !== id)
              throw bookError("WORKER_PROTOCOL_ERROR", "Book worker acknowledged a different input capture.");
            inputRevision = id;
          }
          if (sourceOnly === 3 && data.sourceSetApplied !== true)
            throw bookError("WORKER_PROTOCOL_ERROR", "Book worker did not acknowledge the source-set replacement.");
          if (sourceOnly && inputRevision === null)
            throw bookError("WORKER_PROTOCOL_ERROR", "Book worker did not acknowledge the source delta.");
          if (archive) {
            if (data.bookPdfA !== archive.pdfA || data.bookPdfAStrict !== archive.pdfAStrict)
              throw bookError("UNSUPPORTED_BOOK_PDFA", "The worker did not acknowledge the captured PDF/A emission policy; rebuild the matching package.");
          } else if (data.bookPdfA !== undefined || data.bookPdfAStrict !== undefined)
            throw bookError("WORKER_PROTOCOL_ERROR", "The worker replied with a different PDF/A emission policy.");
          // Keep this acknowledgment even for a PDF-first capture: a later
          // source delta may request HTML/EPUB without resending its options.
          if (data.bookFontEmbedding !== fontEmbedding)
            throw bookError("UNSUPPORTED_BOOK_FONT_EMBEDDING", "The worker did not acknowledge the captured font embedding policy; rebuild the matching package.");
          if (data.bookAuthoringProfile !== authoringProfile)
            throw bookError("UNSUPPORTED_BOOK_PROFILE", "The worker did not acknowledge the captured authoring profile; rebuild the matching package.");
          const sourceField = Object.getOwnPropertyDescriptor(data, "bookSmartPunctuation");
          if ((sourceField && !Object.hasOwn(sourceField, "value"))
              || sourceField?.value !== smartPunctuation
              || (!sourceField && "bookSmartPunctuation" in data))
            throw bookError("UNSUPPORTED_BOOK_SMART_PUNCTUATION", "The worker did not acknowledge the captured source punctuation; rebuild the matching package.");
          const appearanceField = Object.getOwnPropertyDescriptor(data, "bookAppearance");
          if ((appearanceField && !Object.hasOwn(appearanceField, "value"))
              || appearanceField?.value !== appearance)
            throw bookError("UNSUPPORTED_BOOK_APPEARANCE", "The worker did not acknowledge the captured appearance preset; rebuild the matching package.");
          const paletteReceipt = bookAppearanceReceipt(data,
            retainedFormats.has(format) ? appearance : undefined);
          const profileReceipt = bookAuthoringProfileReceipt(data,
            retainedFormats.has(format) || format === "inspection" || format === "search-index" ? authoringProfile : undefined);
          const sourceReceipt = bookSmartPunctuationReceipt(data, smartPunctuation);
          const fontReceipt = bookFontEmbeddingReceipt(data,
            fontFormats.has(format) && fontEmbedding === "full" ? "full" : "subset");
          checkedOutput(data.bytes, data.sourceLength, sourceOutputLimit(format, maxOutputBytes));
          checkedLinkAllowance(data.bytes, format);
          if (verificationCapture) checkedPdfVerification(data, verificationCapture);
          const searchIndex = searchCapture ? checkedSearchIndex(data, searchCapture) : null;
          const renameReport = renameCapture ? parseBookSourceRename(data.bytes, renameCapture) : null;
          if (renameCapture && data.sourceLength !== renameSourceLength)
            throw bookError("WORKER_PROTOCOL_ERROR", "Source rename replied for a different input size.");
          const renderReceipt = bookRenderDiagnosticsReceipt(data, format);
          if (selected !== undefined) {
            if (data.selectedChapter !== selected)
              throw bookError("WORKER_PROTOCOL_ERROR", "Book worker replied for a different chapter.");
            checkedChapterPreview(data, selected, chapterCount);
          }
          const bytes = data.bytes;
          finish(
            null,
            Object.freeze({
              format: `book-${format}`,
              bytes,
              sourceLength: data.sourceLength,
              ...(searchIndex ? { index: searchIndex } : {}),
              ...(["pdf", "pdf-verification"].includes(format) && archive ? archive : {}),
              ...fontReceipt, ...profileReceipt, ...sourceReceipt, ...paletteReceipt, ...renderReceipt,
              ...(renameReport ? { report: renameReport } : {}),
              ...(selected === undefined ? {} : { selectedChapter: selected, previewMode: data.previewMode }),
              ...(inputRevision === null ? {} : { retainedInputRevision: inputRevision }),
              mimeType,
              extension,
              blob: () => new Blob([bytes], { type: mimeType }),
            }),
          );
        } catch (error) {
          finish(error, undefined, true);
        }
      }
      // Reserve the slot before option/chapter getters, signal adapters, or
      // the factory can reenter render(), cancel(), or dispose().
      active = { id, finish };
      let input, transfer;
      try {
        // Claim any idle worker before input/signal adapters can reenter. A
        // failed or cancelled admission releases only this request's endpoint.
        if (sourceOnly) {
          // Validate before claiming the idle endpoint. A stale caller does not
          // destroy the newer capture, and Proxy reentry cannot steal a job.
          const sourceSet = sourceOnly === 3 ? prepareBookSourceSet(files, options) : null;
          const capture = sourceOnly === 2 ? prepareSourceCapture(files, options) : null;
          const sourceUpdate = sourceSet ?? (capture ? { expectedRevision: capture.expectedRevision }
            : prepareBookSourceUpdate(files, options));
          if (settled) return;
          if (!idle)
            throw bookError("BOOK_CAPTURE_EXPIRED", "The retained book was released; render the complete current snapshot first.");
          if (idle.inputRevision === null)
            throw bookError("UNSUPPORTED_BOOK_SOURCE_DELTA", "This worker does not support source deltas; use render() or rebuild the matching worker.");
          if (sourceUpdate.expectedRevision !== idle.inputRevision)
            throw bookError("STALE_BOOK_CAPTURE", "The retained input changed; refresh its revision before applying source changes.");
          if (sourceSet) {
            // Keep the idle baseline separate from containers passed to a
            // Worker-compatible embedding's caller-controlled postMessage hook.
            sources = captureSources({ files: sourceSet.files,
              options: { includeSources: sourceSet.includeSources } });
          } else if (capture) {
            sourceUpdate.files = sourceChanges(idle.sources, capture.sources);
            sources = capture.sources;
          } else sources = updateCapturedSources(idle.sources, sourceUpdate.files);
          if (selected !== undefined) chapterSelection(format, selected, sources.files.length);
          input = sourceSet ? { sourceSet } : { sourceUpdate };
          archive = idle.archive;
          fontEmbedding = idle.fontEmbedding;
          authoringProfile = idle.authoringProfile;
          smartPunctuation = idle.smartPunctuation;
          appearance = idle.appearance;
          worker = takeIdle();
          if (!worker)
            throw bookError("BOOK_CAPTURE_EXPIRED", "The retained endpoint could not be reclaimed; render the complete snapshot again.");
        } else if (!retaining) releaseIdle();
        else worker = takeIdle();
        if (settled) { retireWorker(); return; }
        signal?.addEventListener("abort", onAbort, { once: true });
        if (settled) return;
        if (signal?.aborted) {
          onAbort();
          return;
        }
        if (extractingFont) {
          input = prepareFontCollection(files, options.faceIndex);
          collectionIndex = input.faceIndex;
          collectionBytes = input.fontBytes.length;
        } else if (rename) {
          const prepared = prepareBookSourceRename(files, rename.oldPath, rename.newPath, options);
          input = { files: prepared.files, options: prepared.options };
          const privateSources = captureSources(prepared);
          renameCapture = { files: privateSources.files, options: { includeSources: privateSources.includeSources,
            imageDestinations: Object.freeze([...prepared.options.imageDestinations]) },
            oldPath: prepared.oldPath, newPath: prepared.newPath };
          renameSourceLength = [...privateSources.files, ...privateSources.includeSources]
            .reduce((size, file) => size + bookTextBytes(file.source), 0);
        } else if (!sourceOnly) input = prepareBookInput(
          files,
          format === "inspection" ? bookInspectionOptions(options) : sourceFormats.has(format) ? bookLinkOptions(options) : options,
        );
        if (settled) return;
        if (signal?.aborted) {
          onAbort();
          return;
        }
        if (!sourceOnly && !extractingFont) archive = archivalPolicy(input.options);
        if (!sourceOnly && !extractingFont) fontEmbedding = input.options.fontEmbedding;
        if (!sourceOnly && !extractingFont) authoringProfile = input.options.profile;
        if (!sourceOnly && !extractingFont) smartPunctuation = input.options.smartPunctuation;
        if (!sourceOnly && !extractingFont) appearance = input.options.appearance;
        if (!sourceOnly && retaining) sources = captureSources(input);
        if (format === "search-index")
          searchCapture = pdfVerificationCapture(input.files, input.options.includeSources);
        if (format === "pdf-verification") {
          const captured = sourceOnly ? sources : { files: input.files, includeSources: input.options.includeSources };
          verificationCapture = pdfVerificationCapture(captured.files, captured.includeSources);
        }
        if (selected !== undefined) {
          chapterCount = (sourceOnly ? sources.files : input.files).length;
          chapterSelection(format, selected, chapterCount);
        }
        // Transfer only private copies, never detach caller-owned assets.
        transfer = extractingFont ? [input.fontBytes.buffer] : sourceOnly ? [] : [...input.options.images, ...input.options.fontAssets].map(
          (asset) => asset.bytes.buffer,
        );
      } catch (error) {
        finish(error, undefined, true);
        return;
      }
      try {
        worker ??= workerFactory();
        // The factory may cancel before it returns the worker we now own.
        if (settled) {
          retireWorker();
          return;
        }
        if (
          !worker ||
          ["postMessage", "terminate", "addEventListener", "removeEventListener"].some(
            (method) => typeof worker[method] !== "function",
          )
        ) {
          throw bookError(
            "WORKER_FAILED",
            "workerFactory must return an owned Worker-compatible endpoint.",
          );
        }
        for (const [kind, listener] of [
          ["message", onMessage],
          ["error", onError],
          ["messageerror", onError],
        ]) {
          worker.addEventListener(kind, listener);
          if (settled) return;
        }
        timer = setTimeout(
          () =>
            finish(
              bookError(
                "EXPORT_TIMEOUT",
                "Book export exceeded its time budget; the worker was terminated.",
              ),
            ),
          timeoutMs,
        );
        worker.postMessage({ schemaVersion: 1, id, format, ...input, maxOutputBytes,
          ...(selected === undefined ? {} : { selectedChapter: selected }),
          ...(rename ? { sourceRename: { oldPath: renameCapture.oldPath, newPath: renameCapture.newPath } } : {}),
          ...(retainingBook ? { retainBook: true } : retainingPreview ? { retainPreview: true } : {}) }, transfer);
      } catch (error) {
        finish(bookError("WORKER_FAILED", diagnostic(error).message));
      }
    });
  }
  return Object.freeze({
    // Protocol support, not a claim about the loaded native package.
    supportsChapterPreview: true,
    supportsSourceSet: true,
    extractFontCollectionFace: (bytes, faceIndex = 0, request) =>
      run(bytes, FONT_COLLECTION_FORMAT, { faceIndex }, request),
    renameSource: (files, oldPath, newPath, options, request) =>
      run(files, "source-rename", options, { ...request, sourceRename: { oldPath, newPath } }),
    render: (files, format, options, request) => run(files, format, options, request),
    renderSourceUpdate: (files, format, options, request) => run(files, format, options, request, true),
    renderSources: (files, format, options, request) => run(files, format, options, request, 2),
    // Full chapter/include replacement; presentation settings and assets remain
    // owned by the retained worker. The expected revision is a transport fence.
    renderSourceSet: (files, format, options, request) => run(files, format, options, request, 3),
    cancel,
    cancelPending,
    get hasRetainedPreview() { return ["preview", "chapter-preview"].includes(idle?.format); },
    get hasRetainedBook() { return idle !== null; },
    get retainedInputRevision() { return idle?.inputRevision ?? null; },
    get busy() {
      return active !== null;
    },
    dispose() {
      disposed = true;
      cancel();
    },
  });
}

/** DedicatedWorkerGlobalScope-compatible handler; tests inject transport and
 * engine doubles explicitly. It never fetches a chapter, image or font URL.
 */
export function installBookWorker(scope, engine) {
  let busy = false, capture = null;
  function releaseCapture() {
    const previous = capture;
    capture = null;
    if (previous?.mode === "book") engine.clearRetainedBook?.();
    else if (previous?.mode === "preview") engine.clearRetainedBookPreview?.();
  }
  scope.addEventListener("message", async (event) => {
    const data = event.data;
    const envelope = { schemaVersion: 1, id: data?.id, format: data?.format };
    let owned = false;
    try {
      if (!data || data.schemaVersion !== 1 || !Number.isSafeInteger(data.id) || data.id < 1) {
        throw bookError("WORKER_PROTOCOL_ERROR", "Invalid book request envelope.");
      }
      let [method] = formatInfo(data.format);
      const selected = chapterSelection(data.format, data.selectedChapter);
      const rename = renameSelection(data.format, data.sourceRename);
      if (data.retainPreview !== undefined && typeof data.retainPreview !== "boolean")
        throw bookError("WORKER_PROTOCOL_ERROR", "Invalid preview retention request.");
      if (data.retainBook !== undefined && typeof data.retainBook !== "boolean")
        throw bookError("WORKER_PROTOCOL_ERROR", "Invalid book retention request.");
      if (data.retainBook && data.retainPreview)
        throw bookError("WORKER_PROTOCOL_ERROR", "Choose one book retention mode.");
      if (data.retainBook) {
        const retainedLinks = data.format === "links"
          && (Object.hasOwn(data, "sourceUpdate") || Object.hasOwn(data, "sourceSet"));
        if ((!retainedFormats.has(data.format) && !retainedLinks) || typeof engine.renderRetainedBook !== "function")
          throw bookError("UNSUPPORTED_RETAINED_BOOK", "Rebuild the matching worker for retained publications.");
        method = "renderRetainedBook";
        envelope.retainedBook = true;
      } else if (data.retainPreview) {
        if (!["preview", "chapter-preview"].includes(data.format) || typeof engine.renderRetainedBookPreview !== "function")
          throw bookError("UNSUPPORTED_BOOK_PREVIEW", "Rebuild the matching worker for retained book previews.");
        method = "renderRetainedBookPreview";
        envelope.retainedPreview = true;
      }
      if (busy) throw bookError("BOOK_BUSY", "A book export is already running.");
      if (
        !Number.isInteger(data.maxOutputBytes) ||
        data.maxOutputBytes < 1 ||
        data.maxOutputBytes > LIMIT
      ) {
        throw bookError("INVALID_OPTIONS", "Invalid output limit.");
      }
      busy = true;
      owned = true;
      if (data.format === FONT_COLLECTION_FORMAT) {
        if (data.retainBook || data.retainPreview || Object.hasOwn(data, "files")
            || Object.hasOwn(data, "options") || Object.hasOwn(data, "sourceUpdate")
            || Object.hasOwn(data, "sourceSet"))
          throw bookError("WORKER_PROTOCOL_ERROR", "Font extraction must not carry book source or resource authority.");
        releaseCapture();
        const input = prepareFontCollection(data.fontBytes, data.faceIndex);
        if (typeof engine.fontCollectionFaceCount !== "function"
            || typeof engine.extractFontCollectionFace !== "function")
          throw bookError("UNSUPPORTED_WASM_PACKAGE", "Font collections require the matching renderer and worker package.");
        const faceCount = await engine.fontCollectionFaceCount(input.fontBytes);
        if (!Number.isInteger(faceCount) || faceCount < 1 || faceCount > 1024)
          throw bookError("WORKER_PROTOCOL_ERROR", "The font parser returned an invalid collection face count.");
        if (input.faceIndex >= faceCount)
          throw bookError("FONT_COLLECTION_FACE_INDEX", `This collection has ${faceCount} faces; choose an index from 0 through ${faceCount - 1}.`);
        const selectedBytes = await engine.extractFontCollectionFace(input.fontBytes, input.faceIndex);
        const result = { bytes: selectedBytes, faceIndex: input.faceIndex,
          faceCount, sourceLength: input.fontBytes.length };
        checkedFontFace(result, input.faceIndex, input.fontBytes.length, data.maxOutputBytes);
        const bytes = new Uint8Array(selectedBytes);
        scope.postMessage({ ...envelope, ...result, bytes }, [bytes.buffer]);
        return;
      }
      const mode = data.retainBook ? "book" : data.retainPreview ? "preview" : null;
      let input;
      const sourceSet = Object.hasOwn(data, "sourceSet");
      if (sourceSet || Object.hasOwn(data, "sourceUpdate")) {
        if (!mode || Object.hasOwn(data, "files") || Object.hasOwn(data, "options")
            || (sourceSet && Object.hasOwn(data, "sourceUpdate")))
          throw bookError("WORKER_PROTOCOL_ERROR", "A source mutation must not include another snapshot or change presentation/asset authority.");
        const mutation = sourceSet ? data.sourceSet : data.sourceUpdate;
        if (!capture || capture.mode !== mode || mutation?.expectedRevision !== capture.id)
          throw bookError("STALE_BOOK_CAPTURE", "Source delta does not match the retained worker input.");
        if (data.id <= capture.id)
          throw bookError("STALE_BOOK_CAPTURE", "Source delta request IDs must advance the retained capture.");
        input = sourceSet ? applyBookSourceSet(capture.input, mutation)
          : applyBookSourceUpdate(capture.input, mutation);
      } else {
        if (capture && capture.mode !== mode) releaseCapture();
        input = rename ? prepareBookSourceRename(data.files, rename.oldPath, rename.newPath, data.options) : prepareBookInput(
          data.files,
          data.format === "inspection" ? bookInspectionOptions(data.options) : sourceFormats.has(data.format)
            ? bookLinkOptions(data.options) : data.options,
        );
      }
      if (selected !== undefined) chapterSelection(data.format, selected, input.files.length);
      const archive = archivalPolicy(input.options);
      const fontEmbedding = input.options.fontEmbedding;
      const authoringProfile = input.options.profile;
      const smartPunctuation = input.options.smartPunctuation;
      const appearance = input.options.appearance;
      const args = rename ? [input.files, input.oldPath, input.newPath, input.options] : [input.files, input.options];
      if (data.retainBook) args.push(data.format);
      if (selected !== undefined) args.push(selected);
      if (rename && typeof engine[method] !== "function")
        throw bookError("UNSUPPORTED_BOOK_SOURCE_RENAME", "Rebuild the matching book worker and renderer for source renaming.");
      if (data.format === "pdf-verification" && typeof engine[method] !== "function")
        throw bookError("UNSUPPORTED_BOOK_PDF_VERIFICATION", "Rebuild the matching book worker and renderer for assembled PDF verification.");
      if (data.format === "search-index" && typeof engine[method] !== "function")
        throw bookError("UNSUPPORTED_BOOK_SEARCH_INDEX", "Rebuild the matching book worker and renderer for rendered book search.");
      const searchCapture = data.format === "search-index"
        ? pdfVerificationCapture(input.files, input.options.includeSources) : null;
      const verificationCapture = data.format === "pdf-verification"
        ? pdfVerificationCapture(input.files, input.options.includeSources) : null;
      const result = await engine[method](...args);
      const paletteReceipt = bookAppearanceReceipt(result,
        retainedFormats.has(data.format) ? appearance : undefined);
      const profileReceipt = bookAuthoringProfileReceipt(result,
        retainedFormats.has(data.format) || data.format === "inspection" || data.format === "search-index" ? authoringProfile : undefined);
      const sourceReceipt = bookSmartPunctuationReceipt(result, smartPunctuation);
      const fontReceipt = bookFontEmbeddingReceipt(result,
        fontFormats.has(data.format) && fontEmbedding === "full" ? "full" : "subset");
      checkedOutput(result.bytes, result.sourceLength, sourceOutputLimit(data.format, data.maxOutputBytes));
      checkedLinkAllowance(result.bytes, data.format);
      if (verificationCapture) checkedPdfVerification(result, verificationCapture);
      if (searchCapture) checkedSearchIndex(result, searchCapture);
      if (rename) parseBookSourceRename(result.bytes, input);
      const renderReceipt = bookRenderDiagnosticsReceipt(result, data.format);
      if (["pdf", "pdf-verification"].includes(data.format)) {
        if (archive && (result.pdfA !== archive.pdfA || result.pdfAStrict !== archive.pdfAStrict))
          throw bookError("UNSUPPORTED_BOOK_PDFA", "The renderer did not acknowledge the requested PDF/A emission policy.");
        if (!archive && (result.pdfA !== undefined || result.pdfAStrict !== undefined))
          throw bookError("WORKER_PROTOCOL_ERROR", "The renderer returned an unrequested PDF/A emission policy.");
      }
      // This acknowledges captured settings, not PDF/A certification. PDF and
      // its verification require an actual native receipt, never an echo of
      // unconsumed options. Other outputs do not receive public PDF metadata.
      if (archive) {
        envelope.bookPdfA = archive.pdfA; envelope.bookPdfAStrict = archive.pdfAStrict;
      }
      if (fontEmbedding === "full") envelope.bookFontEmbedding = "full";
      if (authoringProfile !== undefined) envelope.bookAuthoringProfile = authoringProfile;
      if (smartPunctuation === true) envelope.bookSmartPunctuation = true;
      if (appearance !== undefined) envelope.bookAppearance = appearance;
      if (selected !== undefined) {
        checkedChapterPreview(result, selected, input.files.length);
        envelope.selectedChapter = selected;
        envelope.previewMode = result.previewMode;
      }
      // Transfer only the returned view, never a larger backing WASM memory.
      const bytes = result.bytes.slice();
      if (mode) {
        // Publish the revision only after source admission, native export and
        // output validation all succeed. Keep one input, sharing its assets.
        capture = { id: data.id, mode, input };
        envelope.retainedInputRevision = data.id;
        if (sourceSet) envelope.sourceSetApplied = true;
      }
      scope.postMessage({ ...envelope, ...fontReceipt, ...profileReceipt, ...sourceReceipt, ...paletteReceipt, ...renderReceipt, bytes, sourceLength: result.sourceLength }, [bytes.buffer]);
    } catch (error) {
      const previousMode = owned ? capture?.mode : null;
      if (owned) {
        try { releaseCapture(); } catch { /* Report the primary failure. */ }
      }
      if (owned && data.retainBook && previousMode !== "book") {
        try { engine.clearRetainedBook?.(); } catch { /* Report the original failure. */ }
      } else if (owned && data.retainPreview && previousMode !== "preview") {
        try { engine.clearRetainedBookPreview?.(); } catch { /* Report the original failure. */ }
      }
      scope.postMessage({ ...envelope, error: diagnostic(error) });
    } finally {
      if (owned) busy = false;
    }
  });
}

/** Compatibility adapter for existing preview-only embeddings. */
export function createRetainedBookPreview(engine, renderPreview, renderChapterPreview) {
  const retained = createRetainedBook(engine, renderPreview, renderChapterPreview);
  return Object.freeze({
    render: (files, options, selected) => retained.render(files, options,
      selected === undefined ? "preview" : "chapter-preview", selected),
    clear: retained.clear,
  });
}

/** The lifetime fence used by workbench preview/proof/export controllers.
 * A source-set-capable worker may retain resources across structural source
 * edits. Legacy hosts/workers keep their previous configuration-wide fence.
 * An invalid new fence is never evidence that resources are unchanged.
 */
export function bookCollectionResourceRevision(collection, worker) {
  const resource = collection.renderResourceRevision;
  if (resource === undefined || worker.supportsSourceSet !== true
      || typeof worker.renderSourceSet !== "function") return collection.renderConfigurationRevision;
  return Number.isSafeInteger(resource) && resource >= 0 ? resource : NaN;
}

/** Workbench capture selection. Only scalar ownership/configuration fences live
 * here; source baselines belong to the worker client's expiring idle entry.
 * Configuration advances for source shape, settings and assets. The optional
 * resource revision advances only for settings, assets and project replacement.
 * Returns a one-use task; editor/output checkpoint fences stay at call sites.
 */
export function createBookCollectionCapture(collection, worker) {
  let previous = null, serial = 0;
  return function capture() {
    const revision = collection.revision, configuration = collection.renderConfigurationRevision;
    const resource = collection.renderResourceRevision;
    const expectedRevision = worker.retainedInputRevision;
    const baseline = Number.isSafeInteger(configuration) && configuration >= 0
      && Number.isSafeInteger(expectedRevision) && expectedRevision > 0
      && previous?.transport === expectedRevision && typeof collection.project === "function";
    const sameResource = resource === undefined ? previous?.resource === undefined
      : Number.isSafeInteger(resource) && resource >= 0 && previous?.resource === resource;
    const sourceOnly = baseline && sameResource && previous?.configuration === configuration
      && typeof worker.renderSources === "function";
    const sourceSet = baseline && sameResource && resource !== undefined
      && previous?.configuration !== configuration && worker.supportsSourceSet === true
      && typeof worker.renderSourceSet === "function";
    const sourceMethod = sourceOnly ? "renderSources" : sourceSet ? "renderSourceSet" : null;
    const current = () => collection.revision === revision
      && collection.renderConfigurationRevision === configuration && collection.renderResourceRevision === resource;
    const fence = () => {
      if (!current())
        throw bookError("STALE_SOURCE", "The book changed during publication capture; capture it again.");
    };
    let input;
    if (sourceMethod) {
      // project() owns source-only serialization, not snapshot(): source edits,
      // including structural changes, never read or clone an image/font store.
      const project = collection.project();
      if (!Array.isArray(project?.files) || project.files.length > 4096
          || project.files.some(file => !file || (file.role !== undefined
            && file.role !== "chapter" && file.role !== "include")))
        throw bookError("INVALID_PROJECT", "Publication needs a valid source-only project.");
      const files = [], includeSources = [];
      for (const file of project.files) {
        (file.role === "include" ? includeSources : files).push({ path: file.path, source: file.source });
      }
      input = prepareBookInput(files, { ...project.options, includeSources, images: [], fontAssets: [] });
    } else input = collection.snapshot();
    fence();
    let used = false;
    return {
      files: input.files, options: input.options,
      async render(format, request) {
        if (used) throw bookError("BOOK_CAPTURE_USED", "Capture the current book again before another publication.");
        used = true;
        const ticket = ++serial;
        fence();
        try {
          const result = sourceMethod
            ? await worker[sourceMethod](input.files, format, {
              includeSources: input.options.includeSources, expectedRevision }, request)
            : await worker.render(input.files, format, input.options, request);
          if (ticket === serial) {
            const transport = result.retainedInputRevision;
            previous = Number.isSafeInteger(transport) && transport > 0
              && worker.retainedInputRevision === transport && current()
              ? { configuration, resource, transport } : null;
          }
          return result;
        } catch (error) {
          if (ticket === serial) previous = null;
          throw error;
        }
      },
    };
  };
}
