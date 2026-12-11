import { BOOK_LINK_REPORT_MAX_BYTES, bookTextBytes, validateBookLinkReportBytes } from "./book_link_report.mjs";
export { BOOK_LINK_REPORT_MAX_BYTES, bookTextBytes, parseBookLinkReport, validateBookLinkReportBytes } from "./book_link_report.mjs";
import { BOOK_SOURCE_DIAGNOSTICS_MAX_BYTES, parseBookSourceDiagnosticsReport } from "./book_source_diagnostics.mjs";
import { consumeBookPdfResult } from "./book_render_diagnostics.mjs";
import { BOOK_PDF_VERIFICATION_MAX_BYTES, parseBookPdfVerificationReport } from "./book_pdf_verification.mjs";
export { parseBookSourceDiagnosticsReport } from "./book_source_diagnostics.mjs";
// Pure adapter logic. Engine loading is injected so lifecycle and validation
// can be tested without replacing the production renderer or its WASM binary.
import { normalizePdfPage, pdfPageGeometry } from "./pdf_page.mjs";
import { normalizeSmartPunctuation, smartPunctuationReceipt, appearanceReceipt, normalizeAppearance, normalizeAuthoringProfile, normalizeBaselineGridPt, normalizeFontEmbedding, normalizePdfPaginationError, normalizePdfTypographyToken, validateBaselineGridFit } from "./render_typography.mjs";

import { BOOK_SEARCH_INDEX_MAX_BYTES, parseBookSearchIndex } from "./book_search_index.mjs";
const MAX_CHAPTERS = 4096;
const MAX_SOURCE_BYTES = 64 * 1024 * 1024;
const MAX_ASSET_BYTES = 32 * 1024 * 1024;
const MAX_IMAGE_BYTES = 128 * 1024 * 1024;
const SLOTS = new Set([
  "body-regular",
  "body-bold",
  "body-italic",
  "body-bold-italic",
  "mono-regular",
]);

function record(value, name) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new TypeError(`${name} must be an object`);
  }
  return value;
}

function optionalString(value, name) {
  if (value == null) return undefined;
  if (typeof value !== "string") throw new TypeError(`${name} must be a string`);
  bookTextBytes(value, 4 * 1024 * 1024);
  return value;
}

function boolean(value, name) {
  if (value === undefined) return false;
  if (typeof value !== "boolean") throw new TypeError(`${name} must be a boolean`);
  return value;
}

function assetBytes(value) {
  let view;
  if (value instanceof ArrayBuffer) {
    view = new Uint8Array(value);
  } else if (ArrayBuffer.isView(value)) {
    view = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  } else {
    throw new TypeError("asset bytes must be an ArrayBuffer or typed-array view");
  }
  if (view.byteLength === 0 || view.byteLength > MAX_ASSET_BYTES) {
    throw new RangeError("asset bytes must contain 1 through 32 MiB");
  }
  if (Object.prototype.toString.call(view.buffer) === "[object SharedArrayBuffer]") {
    throw new TypeError("copy shared asset bytes into an owned buffer first");
  }
  return view;
}

function imageAsset(value) {
  const image = record(value, "image");
  if (typeof image.destination !== "string" || !image.destination.trim()) {
    throw new TypeError("image destination must be a nonempty book-relative key");
  }
  bookTextBytes(image.destination, 4096);
  return { destination: image.destination.trim(), bytes: assetBytes(image.bytes) };
}

function fontAsset(value) {
  const font = record(value, "font asset");
  if (!SLOTS.has(font.slot)) throw new TypeError("unknown font asset slot");
  if (
    font.weight !== undefined &&
    (!Number.isInteger(font.weight) || font.weight < 1 || font.weight > 1000)
  ) {
    throw new RangeError("font weight must be an integer in 1..=1000");
  }
  return { slot: font.slot, bytes: assetBytes(font.bytes), weight: font.weight };
}

// Match the additive FmdBook.setPdfOptions contract. These values are owned
// primitives/plain records before any await; normalization is idempotent across
// the client, worker and session layers. Defaults need no new WASM methods.
const PDF_OPTION_FIELDS = [
  "typography", "baseFontSize", "headingScale", "tableFontSize", "tocDepth",
  "fitToPages", "codeLineNumbers", "metadataEpochSeconds", "running",
];
function boundedNumber(value, name, min, max, integer = false) {
  if (typeof value !== "number" || !Number.isFinite(value) || value < min || value > max
      || (integer && !Number.isSafeInteger(value))) {
    throw new RangeError(`${name} must be ${integer ? "an integer" : "finite"} in ${min}..=${max}`);
  }
  return value === 0 ? 0 : value;
}
function runningRecord(value, keys, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError(`${label} must be a plain data object`);
  }
  const result = {};
  for (const key of Reflect.ownKeys(value)) {
    const field = Object.getOwnPropertyDescriptor(value, key);
    if (!keys.includes(key) || !field || !Object.hasOwn(field, "value")) {
      throw new TypeError(`${label} has an unsupported field or accessor`);
    }
    result[key] = field.value;
  }
  return result;
}
function bookRunning(value) {
  if (value === undefined || value === null) return undefined;
  const running = runningRecord(value, ["header", "footer", "skipFirstPage"], "running");
  const band = (value, label) => {
    const data = value == null ? {} : runningRecord(value, ["left", "center", "right", "rule", "image"], label);
    const result = {};
    for (const slot of ["left", "center", "right"]) {
      const text = data[slot];
      if (text !== undefined) {
        if (typeof text !== "string") throw new TypeError(`${label}.${slot} must be a string`);
        bookTextBytes(text, 4096);
        if (text.length) result[slot] = text;
      }
    }
    if (boolean(data.rule, `${label}.rule`)) result.rule = true;
    if (data.image !== undefined) {
      const image = runningRecord(data.image, ["dest", "position", "heightPt"], `${label}.image`);
      if (typeof image.dest !== "string" || !image.dest.trim())
        throw new TypeError(`${label}.image.dest must be a nonempty image asset key`);
      const dest = image.dest.trim();
      bookTextBytes(dest, 4096);
      if (image.position !== undefined && !["left", "right"].includes(image.position))
        throw new TypeError(`${label}.image.position must be left or right`);
      const heightPt = image.heightPt === undefined ? undefined
        : boundedNumber(image.heightPt, `${label}.image.heightPt`, 1, 65535, true);
      result.image = Object.freeze({ dest, ...(image.position === undefined ? {} : { position: image.position }),
        ...(heightPt === undefined ? {} : { heightPt }) });
    }
    return Object.freeze(result);
  };
  const header = band(running.header, "running.header"), footer = band(running.footer, "running.footer");
  const skipFirstPage = boolean(running.skipFirstPage, "running.skipFirstPage");
  if (!Object.keys(header).length && !Object.keys(footer).length && !skipFirstPage) return undefined;
  return Object.freeze({ header, footer, skipFirstPage });
}
function bookRenderOptions(options) {
  const result = {};
  if (normalizeSmartPunctuation(options.smartPunctuation)) result.smartPunctuation = true;
  const appearance = normalizeAppearance(options.appearance);
  if (appearance !== undefined) result.appearance = appearance;
  const profile = normalizeAuthoringProfile(options.profile);
  if (profile !== undefined) result.profile = profile;
  const embedding = options.fontEmbedding;
  // Defaults stay absent, preserving captures and old-package compatibility.
  if (embedding !== undefined && normalizeFontEmbedding(embedding) === "full")
    result.fontEmbedding = "full";
  // Read each host property once, including aliases; no later getter can
  // substitute a different value after validation or asynchronous loading.
  const typography = options.typography;
  const optimal = options.optimalPagination;
  const strict = options.strictPagination;
  const backlinks = options.footnoteBacklinks;
  const split = options.splitFootnotes;
  const microtype = options.microtype;
  const protrusion = options.microtypeProtrusion;
  const tokens = [];
  if (typography !== undefined) {
    if (typeof typography !== "string") throw new TypeError("typography must be a comma-separated string");
    bookTextBytes(typography, 256);
    for (const token of typography.split(",").map(token => token.trim()).filter(Boolean)) {
      tokens.push(normalizePdfTypographyToken(token));
    }
  }
  if (boolean(optimal, "optimalPagination")) tokens.push("optimal-pagination");
  if (boolean(strict, "strictPagination")) tokens.push("strict-pagination");
  if (boolean(backlinks, "footnoteBacklinks")) tokens.push("footnote-backlinks");
  if (boolean(split, "splitFootnotes")) tokens.push("split-footnotes");
  if (microtype !== undefined) {
    if (!["off", "protrusion", "expansion", "all"].includes(microtype)) {
      throw new TypeError("microtype must be off, protrusion, expansion, or all");
    }
    // An explicit mode overrides microtype tokens, but not other layout flags.
    for (let i = tokens.length - 1; i >= 0; i--) {
      if (tokens[i] === "protrusion" || tokens[i] === "expansion") tokens.splice(i, 1);
    }
    if (microtype !== "off") tokens.push(microtype === "all" ? "protrusion" : microtype);
  }
  if (boolean(protrusion, "microtypeProtrusion")) tokens.push("protrusion");
  if (tokens.length) {
    result.typography = tokens.join(",");
    bookTextBytes(result.typography, 256);
  }
  for (const [key, min, max, integer] of [
    ["baseFontSize", 6, 24, false], ["headingScale", 1.05, 2, false],
    ["tableFontSize", 5, 24, false], ["tocDepth", 1, 6, true],
    ["fitToPages", 1, 0xffffffff, true], ["metadataEpochSeconds", 0, Number.MAX_SAFE_INTEGER, true],
  ]) {
    const value = options[key];
    if (value !== undefined) result[key] = boundedNumber(value, key, min, max, integer);
  }
  const grid = normalizeBaselineGridPt(options.baselineGridPt);
  validateBaselineGridFit(grid, result.fitToPages);
  // Retained books start with no grid. Explicit zero keeps old-package/default
  // compatibility without requiring an unnecessary new native method.
  if (grid > 0) result.baselineGridPt = grid;
  if (boolean(options.codeLineNumbers, "codeLineNumbers")) result.codeLineNumbers = true;
  const running = bookRunning(options.running);
  if (running !== undefined) result.running = running;
  const format = options.htmlFontFormat;
  if (format !== undefined) {
    if (!["ttf", "woff1", "woff2"].includes(format)) throw new TypeError("htmlFontFormat must be ttf, woff1, or woff2");
    result.htmlFontFormat = format;
  }
  return result;
}
function pdfOptionArgs(settings) {
  if (!PDF_OPTION_FIELDS.some(key => settings[key] !== undefined)) return null;
  const running = settings.running;
  const slots = running ? [running.header, running.footer].flatMap(band =>
    [band.left ?? "", band.center ?? "", band.right ?? ""]) : [];
  const args = [settings.typography, settings.baseFontSize, settings.headingScale, settings.tableFontSize,
    settings.tocDepth, settings.fitToPages, settings.codeLineNumbers ?? false, settings.metadataEpochSeconds,
    slots, running?.header.rule ?? false, running?.footer.rule ?? false, running?.skipFirstPage ?? false];
  if (pdfOptionMethod(settings) === "setPdfOptionsWithRunningImages") {
    const images = [running.header.image, running.footer.image];
    args.push(images.map(image => image?.dest ?? ""),
      new Uint32Array(images.map(image => image?.position === "right" ? 1 : 0)),
      new Uint32Array(images.map(image => image?.heightPt ?? 0)));
  }
  return args;
}
function pdfOptionMethod(settings) {
  return settings.running?.header.image || settings.running?.footer.image
    ? "setPdfOptionsWithRunningImages" : "setPdfOptions";
}
function requireBookOptions(target, settings) {
  if (settings.appearance !== undefined && typeof target?.setAppearance !== "function") {
    throw updateError("UNSUPPORTED_BOOK_APPEARANCE",
      "this WASM build lacks FmdBook.setAppearance; rebuild the matching package for book appearance presets");
  }
  if (settings.profile !== undefined && typeof target?.setAuthoringProfile !== "function") {
    throw updateError("UNSUPPORTED_BOOK_PROFILE",
      "this WASM build lacks FmdBook.setAuthoringProfile; rebuild the matching package for book authoring profiles");
  }
  if (settings.fontEmbedding === "full" && typeof target?.setFontEmbedding !== "function") {
    throw Object.assign(new Error(
      "this WASM build lacks FmdBook.setFontEmbedding; rebuild the matching package for full book fonts",
    ), { code: "UNSUPPORTED_BOOK_FONT_EMBEDDING" });
  }
  for (const [name, requested] of [
    [pdfOptionMethod(settings), pdfOptionArgs(settings) !== null],
    ["setHtmlFontFormat", settings.htmlFontFormat !== undefined],
    ["setBaselineGridPt", settings.baselineGridPt !== undefined],
  ]) {
    if (requested && typeof target?.[name] !== "function") {
      throw Object.assign(new Error(
        `this WASM build lacks FmdBook.${name}; rebuild the matching package for book rendering options`,
      ), { code: "UNSUPPORTED_BOOK_OPTIONS" });
    }
  }
}

/** Validate the actual font-bearing exporter receipt. An omitted expectation
 * only validates shape; explicit subset requires omission for old defaults. */
export function bookFontEmbeddingReceipt(result, expected) {
  const embedding = result?.fontEmbedding;
  if ((embedding !== undefined && embedding !== "full")
      || (expected === "full" && embedding !== "full")
      || (expected === "subset" && embedding !== undefined)) {
    throw Object.assign(new Error(
      "The book exporter did not acknowledge the captured font embedding policy; rebuild matching renderer and worker packages.",
    ), { code: "UNSUPPORTED_BOOK_FONT_EMBEDDING" });
  }
  return embedding === "full" ? { fontEmbedding: "full" } : {};
}

/** Validate a successful native authoring-dialect receipt. Omitting the second
 * argument validates and propagates shape only; an explicit undefined expectation
 * requires the historical default to remain absent. */
export function bookAuthoringProfileReceipt(result, expected) {
  const profile = result?.profile;
  if ((profile !== undefined && profile !== "commonmark-gfm" && profile !== "gfm-plus")
      || (arguments.length > 1 && profile !== expected)) {
    throw updateError("UNSUPPORTED_BOOK_PROFILE",
      "The book exporter did not acknowledge the captured authoring profile; rebuild matching renderer and worker packages.");
  }
  return profile === undefined ? {} : { profile };
}

/** Source punctuation is acknowledged by the native parsed book, including
 * source-only operations. False/omitted defaults keep their legacy envelopes. */
export function bookSmartPunctuationReceipt(result, expected) {
  if (arguments.length < 2)
    expected = Object.getOwnPropertyDescriptor(result ?? {}, "smartPunctuation")?.value === true;
  return smartPunctuationReceipt(result, expected, "UNSUPPORTED_BOOK_SMART_PUNCTUATION");
}

function requireBookSourcePolicy(raw, smartPunctuation, acknowledged = false) {
  const actual = raw.smartPunctuation;
  if ((actual !== undefined && typeof actual !== "boolean")
      || (smartPunctuation ? actual !== true : actual === true)
      || (acknowledged && actual !== smartPunctuation)) {
    throw updateError("UNSUPPORTED_BOOK_SMART_PUNCTUATION",
      "The native book did not acknowledge source-aware smart punctuation; rebuild the matching WASM package.");
  }
}

/** Validate and propagate the palette applied by the renderer. An omitted
 * expectation validates shape only; explicit undefined requires omission. */
export function bookAppearanceReceipt(result, expected) {
  if (arguments.length < 2) {
    expected = result && typeof result === "object"
      ? Object.getOwnPropertyDescriptor(result, "appearance")?.value : undefined;
  }
  return appearanceReceipt(result, expected, "UNSUPPORTED_BOOK_APPEARANCE");
}

// PDF/A is an emission policy, not a claim of independent conformance. Keep
// defaults absent so ordinary captures and old native packages are unchanged.
function archivalOptions(profile, strict) {
  if (profile !== undefined && profile !== "off" && profile !== "2b")
    throw updateError("INVALID_OPTIONS", "pdfA must be off or 2b.");
  if (strict !== undefined && typeof strict !== "boolean")
    throw updateError("INVALID_OPTIONS", "pdfAStrict must be a boolean.");
  if (strict === true && profile !== "2b")
    throw updateError("INVALID_OPTIONS", "pdfAStrict requires pdfA: 2b.");
  return profile === "2b" ? { pdfA: "2b", pdfAStrict: strict === true } : {};
}

function normalizeOptions(value) {
  const options = record(value, "options");
  const archive = archivalOptions(options.pdfA, options.pdfAStrict);
  const renderOptions = bookRenderOptions(options);
  const page = normalizePdfPage(options.page);
  const font = options.font ?? "sans";
  const darkMode = options.darkMode ?? "auto";
  if (font !== "sans" && font !== "serif") throw new TypeError("font must be sans or serif");
  if (!["auto", "disabled", "light", "system"].includes(darkMode)) {
    throw new TypeError("darkMode must be auto or disabled (light/system aliases accepted)");
  }
  const fontScale = options.fontScale;
  if (
    fontScale !== undefined &&
    (typeof fontScale !== "number" ||
      !Number.isFinite(fontScale) ||
      !Number.isFinite(Math.fround(fontScale)) ||
      Math.fround(fontScale) <= 0)
  ) {
    throw new RangeError("fontScale must be a finite, positive f32-representable number");
  }
  const expandIncludes = options.expandIncludes;
  const expansion = expandIncludes === undefined ? true : boolean(expandIncludes, "expandIncludes");
  const includeSources = options.includeSources ?? [];
  const images = options.images ?? [];
  const fonts = options.fontAssets ?? [];
  if (!Array.isArray(images) || images.length > MAX_CHAPTERS) {
    throw new RangeError("images must be an array with at most 4096 assets");
  }
  if (!Array.isArray(fonts) || fonts.length > SLOTS.size) {
    throw new RangeError("fontAssets must be an array with at most five slots");
  }
  const normalizedImages = images.map(imageAsset);
  if (normalizedImages.reduce((sum, image) => sum + image.bytes.byteLength, 0) > MAX_IMAGE_BYTES) {
    throw new RangeError("image bytes exceed the 128 MiB aggregate limit");
  }
  return {
    title: optionalString(options.title, "title"),
    author: optionalString(options.author, "author"),
    lang: optionalString(options.lang, "lang"),
    customCss: optionalString(options.customCss, "customCss"),
    toc: boolean(options.toc, "toc"),
    pageNumbers: boolean(options.pageNumbers, "pageNumbers"),
    page,
    font,
    darkMode,
    fontScale,
    expandIncludes: expansion,
    includeSources,
    images: normalizedImages,
    fontAssets: fonts.map(fontAsset),
    ...renderOptions,
    ...archive,
  };
}

function normalizeFiles(files, minimum = 1, maxCount = MAX_CHAPTERS, maxBytes = MAX_SOURCE_BYTES) {
  const count = Array.isArray(files) ? files.length : -1;
  if (!Number.isInteger(count) || count < minimum || count > maxCount) {
    throw new RangeError(
      "book needs at least one chapter and at most 4096 chapter/include sources combined",
    );
  }
  const paths = [],
    sources = [];
  let total = 0;
  // Array admission must bound actual traversal, not trust a custom iterator
  // or a length getter that changes after the count check.
  for (let index = 0; index < count; index++) {
    const file = files[index];
    record(file, "book source");
    // Capture getters once: the validated strings are the strings sent to Rust.
    const path = file.path,
      source = file.source;
    if (typeof path !== "string" || typeof source !== "string") {
      throw new TypeError("each book source needs string path and source fields");
    }
    for (const text of [path, source]) {
      if (text.length > maxBytes - total) {
        throw new RangeError("book source text and paths exceed 64 MiB combined");
      }
      total += bookTextBytes(text, maxBytes - total);
    }
    paths.push(path);
    sources.push(source);
  }
  return { paths, sources, total };
}

/** Capture host inputs before any asynchronous initialization or transfer.
 * Clone admitted assets only after validating the complete aggregate budget.
 * Internal transport helper; never detaches or retains caller-owned buffers.
 */
export function prepareBookInput(files, options = {}) {
  const normalized = normalizeFiles(files),
    settings = normalizeOptions(options);
  const resources = normalizeFiles(
    settings.includeSources,
    0,
    MAX_CHAPTERS - normalized.paths.length,
    MAX_SOURCE_BYTES - normalized.total,
  );
  if (!settings.expandIncludes && resources.paths.length) {
    throw new TypeError(
      "includeSources requires expandIncludes; remove resources or enable expansion",
    );
  }
  settings.includeSources = resources.paths.map((path, i) => ({
    path,
    source: resources.sources[i],
  }));
  settings.images = settings.images.map((image) => ({ ...image, bytes: image.bytes.slice() }));
  settings.fontAssets = settings.fontAssets.map((font) => ({ ...font, bytes: font.bytes.slice() }));
  return {
    files: normalized.paths.map((path, i) => ({ path, source: normalized.sources[i] })),
    options: settings,
  };
}

/** Source checks need the authoring dialect and expansion policy only. Do not even read
 * image/font/CSS getters on this path, much less clone or transfer their bytes. */
export function bookLinkOptions(options = {}) {
  record(options, "options");
  const profile = normalizeAuthoringProfile(options.profile);
  const smartPunctuation = normalizeSmartPunctuation(options.smartPunctuation);
  return {
    ...(profile === undefined ? {} : { profile }),
    ...(smartPunctuation ? { smartPunctuation: true } : {}),
    includeSources: options.includeSources,
    expandIncludes: options.expandIncludes,
  };
}

function output(bytes, kind, sourceLength, archive = {}) {
  if (!(bytes instanceof Uint8Array))
    throw new TypeError("renderer did not return Uint8Array bytes");
  const [format, mimeType, extension] = {
    pdf: ["book-pdf", "application/pdf", "pdf"],
    epub: ["book-epub", "application/epub+zip", "epub"],
    site: ["book-site", "application/zip", "zip"],
    chapterPreview: ["book-chapter-preview", "application/json", "json"],
    pdfVerification: ["book-pdf-verification", "application/json", "json"],
  }[kind];
  return Object.freeze({
    format,
    mimeType,
    extension,
    sourceLength,
    bytes,
    ...archive,
    blob() {
      return new Blob([bytes], { type: mimeType });
    },
    filename(baseName = "book") {
      return `${String(baseName)}.${extension}`;
    },
  });
}

// Export-local policy/page overrides cannot reset metadata or replace assets.
// Inspect data descriptors only, then reacquire the live native handle.
function exportPdfOptions(value, fallback) {
  const invalid = () => Object.assign(new TypeError(
    "book PDF export options must be a plain data object containing only page, pdfA and pdfAStrict"),
  { code: "INVALID_OPTIONS" });
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) throw invalid();
  const fields = {};
  for (const key of Reflect.ownKeys(value)) {
    const field = Object.getOwnPropertyDescriptor(value, key);
    if (!["page", "pdfA", "pdfAStrict"].includes(key)
        || !field || !Object.hasOwn(field, "value")) throw invalid();
    fields[key] = field.value;
  }
  const profile = fields.pdfA === undefined ? fallback.pdfA : fields.pdfA;
  // Explicit OFF also disables inherited strictness for THIS export only.
  // An explicitly supplied strict:true with OFF remains an admission error.
  const strict = fields.pdfAStrict === undefined
    ? (fields.pdfA === "off" ? false : fallback.pdfAStrict) : fields.pdfAStrict;
  return {
    page: fields.page === undefined ? fallback.page : normalizePdfPage(fields.page),
    ...archivalOptions(profile, strict),
  };
}

function updateError(code, message) {
  return Object.assign(new Error(message), { code });
}
function isRevision(value) {
  return Number.isInteger(value) && value >= 0 && value <= 0xffffffff;
}
function currentSourceRevision(raw) {
  if (typeof raw.updateSources !== "function") {
    throw updateError("UNSUPPORTED_BOOK_UPDATE",
      "this WASM build lacks FmdBook.updateSources; rebuild the matching package for source editing");
  }
  const revision = raw.sourceRevision;
  if (!isRevision(revision)) {
    throw updateError("INVALID_BOOK_UPDATE_REPORT", "Book source revision is invalid.");
  }
  return revision;
}
function expectedSourceRevision(options, fallback) {
  const invalid = () => updateError("INVALID_OPTIONS",
    "Source update options must contain only an integer expectedRevision in 0..=4294967295.");
  if (!options || typeof options !== "object" || Array.isArray(options)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(options))) throw invalid();
  let expected = fallback;
  for (const key of Reflect.ownKeys(options)) {
    const field = Object.getOwnPropertyDescriptor(options, key);
    if (key !== "expectedRevision" || !field || !Object.hasOwn(field, "value")) throw invalid();
    if (field.value !== undefined) expected = field.value;
  }
  if (!isRevision(expected)) throw invalid();
  return expected;
}

// This is a wire-contract check, not a second Markdown/include implementation.
// Validate after native success against the actual post-update renderer state.
function sourceUpdateReport(json, before, submittedCount, raw) {
  const invalid = () => updateError("INVALID_BOOK_UPDATE_REPORT",
    "The source update result is invalid or mismatched; the book session was disposed. Recreate it from your source capture.");
  let report;
  try {
    bookTextBytes(json, 64 * 1024);
    report = JSON.parse(json);
  } catch { throw invalid(); }
  const count = report?.changed_sources, reparsed = report?.reparsed_chapters;
  if (!report || report.schema !== "fmd-book-source-update-v1"
      || !isRevision(report.revision) || !Number.isInteger(count) || count < 0 || count > submittedCount
      || report.revision !== before.revision + (count > 0 ? 1 : 0)
      || report.chapter_count !== before.chapters || report.chapter_count !== raw.chapterCount
      || !Number.isInteger(report.source_length) || report.source_length < 0
      || report.source_length > MAX_SOURCE_BYTES || report.source_length !== raw.sourceLength
      || report.revision !== raw.sourceRevision
      || !Array.isArray(reparsed) || reparsed.length > before.chapters
      || (count === 0 && (reparsed.length !== 0 || report.source_length !== before.bytes))) throw invalid();
  let previous = -1;
  for (const index of reparsed) {
    if (!Number.isInteger(index) || index <= previous || index >= before.chapters) throw invalid();
    previous = index;
  }
  return Object.freeze({
    revision: report.revision,
    sourceLength: report.source_length,
    chapterCount: report.chapter_count,
    changedSources: count,
    reparsedChapters: Object.freeze(reparsed),
  });
}

// Whole-collection replacement has a distinct wire contract: the chapter count
// and include membership may change. Never infer rollback from a bad receipt
// after the native transaction has returned success.
function sourceSetOptions(options, fallback) {
  const invalid = () => updateError("INVALID_OPTIONS",
    "Source-set options must contain only includeSources and an integer expectedRevision in 0..=4294967295.");
  if (!options || typeof options !== "object" || Array.isArray(options)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(options))) throw invalid();
  let expected = fallback, resources = [];
  for (const key of Reflect.ownKeys(options)) {
    const field = Object.getOwnPropertyDescriptor(options, key);
    if (!["includeSources", "expectedRevision"].includes(key)
        || !field || !Object.hasOwn(field, "value")) throw invalid();
    if (field.value !== undefined) {
      if (key === "expectedRevision") expected = field.value;
      else resources = field.value;
    }
  }
  if (!isRevision(expected)) throw invalid();
  return { expected, resources };
}

function sourceSetReport(json, before, submitted, raw) {
  const invalid = () => updateError("INVALID_BOOK_SOURCE_SET_REPORT",
    "The source-set result is invalid or mismatched; the book session was disposed. Recreate it from your source capture.");
  let report;
  try {
    bookTextBytes(json, 4096);
    report = JSON.parse(json);
  } catch { throw invalid(); }
  if (!report || report.schema !== "fmd-book-source-set-v1"
      || typeof report.changed !== "boolean" || !isRevision(report.revision)
      || report.revision !== before.revision + (report.changed ? 1 : 0)
      || report.revision !== raw.sourceRevision
      || report.chapter_count !== submitted.chapters || report.chapter_count !== raw.chapterCount
      || report.resource_count !== submitted.resources
      || report.source_length !== submitted.bytes || report.source_length !== raw.sourceLength
      || report.reparsed_chapter_count !== (report.changed ? submitted.chapters : 0)
      || (!report.changed && (submitted.chapters !== before.chapters || submitted.bytes !== before.bytes))) {
    throw invalid();
  }
  return Object.freeze({
    revision: report.revision,
    sourceLength: report.source_length,
    chapterCount: report.chapter_count,
    resourceCount: report.resource_count,
    changed: report.changed,
    reparsedChapterCount: report.reparsed_chapter_count,
  });
}

export function createBookBindings(loadBookClass) {
  class BookSession {
    #raw;
    #pdfOptions;
    #htmlReceipt;
    #renderReceipt;
    #chapterPaths;
    #updating = false;
    constructor(raw, settings, paths) {
      this.#raw = raw;
      this.#chapterPaths = [...paths];
      this.#renderReceipt = Object.freeze({ ...bookAuthoringProfileReceipt(settings),
        ...bookSmartPunctuationReceipt(settings),
        ...bookAppearanceReceipt(settings) });
      this.#htmlReceipt = Object.freeze({ ...this.#renderReceipt,
        ...(settings.fontEmbedding === "full" ? { fontEmbedding: "full" } : {}) });
      this.#pdfOptions = Object.freeze({ page: settings.page,
        ...archivalOptions(settings.pdfA, settings.pdfAStrict) });
    }
    #live() {
      if (this.#raw === null) throw new Error("book session has been disposed");
      requireBookSourcePolicy(this.#raw, this.#renderReceipt.smartPunctuation === true);
      return this.#raw;
    }
    get smartPunctuation() {
      this.#live();
      return this.#renderReceipt.smartPunctuation === true;
    }
    setSmartPunctuation(enabled) {
      if (typeof enabled !== "boolean")
        throw updateError("INVALID_OPTIONS", "smartPunctuation must be boolean");
      const raw = this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      if (enabled === (this.#renderReceipt.smartPunctuation === true)) return this;
      if (typeof raw.setSmartPunctuation !== "function")
        throw updateError("UNSUPPORTED_BOOK_SMART_PUNCTUATION",
          "This WASM build lacks FmdBook.setSmartPunctuation; rebuild the matching package to reparse retained sources.");
      this.#updating = true;
      try {
        try { raw.setSmartPunctuation(enabled); }
        catch (error) {
          if (typeof error === "string") throw new Error(error.slice(0, 2048));
          throw error;
        }
        // A successful but mismatched mutation leaves no usable source-policy
        // acknowledgment. Retire that native handle instead of relabeling output.
        try { requireBookSourcePolicy(raw, enabled, true); }
        catch (error) { this.dispose(); throw error; }
        const { smartPunctuation: _previous, ...render } = this.#renderReceipt;
        const { smartPunctuation: _previousHtml, ...html } = this.#htmlReceipt;
        this.#renderReceipt = Object.freeze({ ...render, ...(enabled ? { smartPunctuation: true } : {}) });
        this.#htmlReceipt = Object.freeze({ ...html, ...(enabled ? { smartPunctuation: true } : {}) });
        return this;
      } finally { this.#updating = false; }
    }
    get chapterCount() {
      return this.#live().chapterCount;
    }
    get sourceLength() {
      return this.#live().sourceLength;
    }
    get sourceRevision() {
      return currentSourceRevision(this.#live());
    }
    updateSources(files, options = {}) {
      this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      // Hold the admission slot before inspecting host getters or Proxy traps.
      this.#updating = true;
      try {
        const raw = this.#live();
        const before = { revision: currentSourceRevision(raw), chapters: raw.chapterCount, bytes: raw.sourceLength };
        const expected = expectedSourceRevision(options, before.revision);
        const stale = () => updateError("STALE_BOOK_REVISION", "Book source changed; refresh the capture before applying this update.");
        if (expected !== before.revision) throw stale();
        const normalized = normalizeFiles(files);
        // Admission may run user code. Never call an old/freed handle after it.
        const live = this.#live();
        if (currentSourceRevision(live) !== expected) throw stale();
        let json;
        try {
          json = live.updateSources(normalized.paths, normalized.sources, expected);
        } catch (error) {
          if (typeof error === "string") throw new Error(error.slice(0, 2048));
          throw error;
        }
        try {
          return sourceUpdateReport(json, before, normalized.paths.length, this.#live());
        } catch (error) {
          // Native success may already have changed source. Quarantine a bad
          // report; never pretend that protocol validation rolled the edit back.
          try { this.dispose(); } catch { /* The raw handle remains retired. */ }
          if (error?.code === "INVALID_BOOK_UPDATE_REPORT") throw error;
          throw updateError("INVALID_BOOK_UPDATE_REPORT",
            "Cannot verify the source update; the book session was disposed. Recreate it from your source capture.");
        }
      } finally {
        this.#updating = false;
      }
    }
    replaceSources(files, options = {}) {
      this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      // Share admission with selective updates before any caller code can run.
      this.#updating = true;
      try {
        const raw = this.#live();
        if (typeof raw.replaceSources !== "function") {
          throw updateError("UNSUPPORTED_BOOK_SOURCE_SET",
            "this WASM build lacks FmdBook.replaceSources; rebuild the matching package for collection editing");
        }
        const before = { revision: currentSourceRevision(raw), chapters: raw.chapterCount, bytes: raw.sourceLength };
        const { expected, resources: selected } = sourceSetOptions(options, before.revision);
        const stale = () => updateError("STALE_BOOK_REVISION", "Book source changed; refresh the capture before replacing this collection.");
        if (expected !== before.revision) throw stale();
        const chapters = normalizeFiles(files);
        const resources = normalizeFiles(selected, 0,
          MAX_CHAPTERS - chapters.paths.length, MAX_SOURCE_BYTES - chapters.total);
        const pathBytes = [...chapters.paths, ...resources.paths]
          .reduce((total, path) => total + bookTextBytes(path), 0);
        const submitted = { chapters: chapters.paths.length, resources: resources.paths.length,
          bytes: chapters.total + resources.total - pathBytes };
        const live = this.#live();
        if (currentSourceRevision(live) !== expected) throw stale();
        let json;
        try {
          json = live.replaceSources(chapters.paths, chapters.sources,
            resources.paths, resources.sources, expected);
        } catch (error) {
          if (typeof error === "string") throw new Error(error.slice(0, 2048));
          throw error;
        }
        try {
          const report = sourceSetReport(json, before, submitted, this.#live());
          this.#chapterPaths = [...chapters.paths];
          return report;
        } catch (error) {
          try { this.dispose(); } catch { /* Keep the raw handle retired. */ }
          if (error?.code === "INVALID_BOOK_SOURCE_SET_REPORT") throw error;
          throw updateError("INVALID_BOOK_SOURCE_SET_REPORT",
            "Cannot verify the source-set replacement; the book session was disposed. Recreate it from your source capture.");
        }
      } finally {
        this.#updating = false;
      }
    }
    setImage(destination, bytes) {
      const raw = this.#live();
      const asset = imageAsset({ destination, bytes });
      raw.setImage(asset.destination, asset.bytes);
      return this;
    }
    setFont(slot, bytes, weight) {
      const raw = this.#live();
      const asset = fontAsset({ slot, bytes, weight });
      raw.setFont(asset.slot, asset.bytes);
      if (asset.weight !== undefined) raw.setFontWeight(asset.slot, asset.weight);
      return this;
    }
    renderPdf(options = {}) {
      this.#live();
      const { page, ...archive } = exportPdfOptions(options, this.#pdfOptions);
      // A Proxy trap may dispose the session during admission. Never retain a
      // pre-validation raw handle across caller-controlled object inspection.
      const raw = this.#live();
      const reported = archive.pdfA === "2b" ? "renderPdfArchivalReported"
        : page === undefined ? "renderPdfReported" : "renderPdfWithPageReported";
      if (typeof raw[reported] === "function") {
        const args = archive.pdfA === "2b" ? [archive.pdfA, archive.pdfAStrict, pdfPageGeometry(page)]
          : page === undefined ? [] : [pdfPageGeometry(page)];
        try {
          const sourceLength = raw.sourceLength;
          const result = consumeBookPdfResult(raw[reported](...args), sourceLength);
          return output(result.bytes, "pdf", sourceLength,
            { ...archive, ...this.#renderReceipt, diagnostics: result.diagnostics });
        } catch (error) {
          error = normalizePdfPaginationError(error);
          if (typeof error === "string") throw new Error(error.slice(0, 2048));
          throw error;
        }
      }
      if (archive.pdfA === "2b") {
        if (typeof raw.renderPdfArchival !== "function") {
          throw updateError("UNSUPPORTED_BOOK_PDFA",
            "this WASM build lacks FmdBook.renderPdfArchival; rebuild the matching package for book PDF/A emission");
        }
        let bytes;
        try {
          bytes = raw.renderPdfArchival(archive.pdfA, archive.pdfAStrict, pdfPageGeometry(page));
        } catch (error) {
          error = normalizePdfPaginationError(error);
          if (typeof error === "string") throw new Error(error.slice(0, 2048));
          throw error;
        }
        return output(bytes, "pdf", raw.sourceLength, { ...archive, ...this.#renderReceipt });
      }
      if (page === undefined) {
        try {
          return output(raw.renderPdf(), "pdf", raw.sourceLength, this.#renderReceipt);
        } catch (error) {
          throw normalizePdfPaginationError(error);
        }
      }
      if (typeof raw.renderPdfWithPage !== "function") {
        throw Object.assign(new Error(
          "this WASM build lacks FmdBook.renderPdfWithPage; rebuild the matching package for book PDF page geometry",
        ), { code: "UNSUPPORTED_PDF_PAGE" });
      }
      let bytes;
      try {
        bytes = raw.renderPdfWithPage(pdfPageGeometry(page));
      } catch (error) {
        error = normalizePdfPaginationError(error);
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      return output(bytes, "pdf", raw.sourceLength, this.#renderReceipt);
    }
    verifyPdf(options = {}) {
      this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      const { page, ...archive } = exportPdfOptions(options, this.#pdfOptions);
      // Admission can invoke Proxy traps; reacquire the handle and current
      // chapter capture after caller code, as for PDF publication.
      const raw = this.#live();
      if (typeof raw.verifyPdf !== "function") {
        throw updateError("UNSUPPORTED_BOOK_PDF_VERIFICATION",
          "this WASM build lacks FmdBook.verifyPdf; rebuild the matching package for assembled book PDF verification");
      }
      let json;
      try {
        json = raw.verifyPdf(archive.pdfA ?? "off", archive.pdfAStrict ?? false, pdfPageGeometry(page));
      } catch (error) {
        error = normalizePdfPaginationError(error);
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      try { bookTextBytes(json, BOOK_PDF_VERIFICATION_MAX_BYTES); }
      catch { throw updateError("INVALID_BOOK_PDF_VERIFICATION", "Book PDF verification must return complete bounded UTF-8 JSON."); }
      const bytes = new TextEncoder().encode(json);
      const report = parseBookPdfVerificationReport(bytes, this.#chapterPaths);
      if (report.navigation.chapters.length !== raw.chapterCount) {
        throw updateError("INVALID_BOOK_PDF_VERIFICATION", "PDF verification does not match the retained chapter count.");
      }
      return output(bytes, "pdfVerification", raw.sourceLength, { ...archive, ...this.#renderReceipt });
    }
    renderEpub() {
      const raw = this.#live();
      return output(raw.renderEpub(), "epub", raw.sourceLength, this.#htmlReceipt);
    }
    renderSite() {
      const raw = this.#live();
      return output(raw.renderSite(), "site", raw.sourceLength, this.#htmlReceipt);
    }
    get supportsChapterPreview() {
      return typeof this.#live().renderChapterPreview === "function";
    }
    renderChapterPreview(selected = 0) {
      const raw = this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      const count = raw.chapterCount;
      const index = chapterPreviewIndex(selected, count);
      if (typeof raw.renderChapterPreview !== "function") {
        throw updateError("UNSUPPORTED_BOOK_CHAPTER_PREVIEW",
          "this WASM build lacks FmdBook.renderChapterPreview; rebuild the matching package for on-demand chapter previews");
      }
      let bytes;
      try {
        bytes = raw.renderChapterPreview(index);
      } catch (error) {
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      // Validate the native reply against the requested chapter, not merely
      // its declared schema. Rendering is read-only; failures do not edit source.
      parseBookChapterPreview(bytes, index, count);
      return output(bytes, "chapterPreview", raw.sourceLength, this.#htmlReceipt);
    }
    searchIndex() {
      const raw = this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      if (typeof raw.searchIndex !== "function")
        throw updateError("UNSUPPORTED_BOOK_SEARCH_INDEX",
          "this WASM build lacks FmdBook.searchIndex; rebuild the matching package for rendered book search");
      let json;
      try { json = raw.searchIndex(); }
      catch (error) {
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      bookTextBytes(json, BOOK_SEARCH_INDEX_MAX_BYTES);
      const bytes = new TextEncoder().encode(json);
      const index = parseBookSearchIndex(bytes, this.#chapterPaths);
      if (index.chapters.length !== raw.chapterCount)
        throw updateError("INVALID_BOOK_SEARCH_INDEX", "Search index does not match the retained chapter count.");
      return Object.freeze({ format: "book-search-index", mimeType: "application/json",
        extension: "json", bytes, sourceLength: raw.sourceLength,
        ...bookAuthoringProfileReceipt(this.#renderReceipt),
        ...bookSmartPunctuationReceipt(this.#renderReceipt),
        blob: () => new Blob([bytes], { type: "application/json" }),
        filename: (baseName = "book-search-index") => `${String(baseName)}.json` });
    }
    sourceDiagnostics() {
      const raw = this.#live();
      if (this.#updating) throw updateError("BOOK_BUSY", "A book source update is already being admitted.");
      if (typeof raw.sourceDiagnostics !== "function") {
        throw updateError("UNSUPPORTED_BOOK_SOURCE_DIAGNOSTICS",
          "this WASM build lacks FmdBook.sourceDiagnostics; rebuild the matching package for book parser diagnostics");
      }
      let json;
      try {
        json = raw.sourceDiagnostics();
      } catch (error) {
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      bookTextBytes(json, BOOK_SOURCE_DIAGNOSTICS_MAX_BYTES);
      const bytes = new TextEncoder().encode(json);
      const report = parseBookSourceDiagnosticsReport(bytes, this.#chapterPaths);
      if (report.chapters.length !== raw.chapterCount) {
        throw updateError("INVALID_BOOK_SOURCE_DIAGNOSTICS", "Parser diagnostics do not match the retained chapter count.");
      }
      return Object.freeze({ format: "book-diagnostics", mimeType: "application/json",
        extension: "json", bytes, sourceLength: raw.sourceLength,
        ...bookSmartPunctuationReceipt(this.#renderReceipt),
        blob: () => new Blob([bytes], { type: "application/json" }),
        filename: (baseName = "book-source-diagnostics") => `${String(baseName)}.json` });
    }
    validateLinks() {
      const raw = this.#live();
      if (typeof raw.validateLinks !== "function") {
        throw new Error(
          "this WASM build lacks FmdBook.validateLinks; rebuild the matching package for book link checks",
        );
      }
      let json;
      try {
        json = raw.validateLinks();
      } catch (error) {
        if (typeof error === "string") throw new Error(error.slice(0, 2048));
        throw error;
      }
      bookTextBytes(json, BOOK_LINK_REPORT_MAX_BYTES);
      if (!json) throw new Error("book link checker returned an empty report");
      const bytes = new TextEncoder().encode(json),
        sourceLength = raw.sourceLength;
      const report = validateBookLinkReportBytes(bytes, this.#chapterPaths);
      if (report.chapters.length !== raw.chapterCount) {
        throw updateError("INVALID_LINK_REPORT", "Link findings do not match the retained chapter count.");
      }
      return Object.freeze({
        format: "book-links",
        mimeType: "application/json",
        extension: "json",
        bytes,
        sourceLength,
        ...bookSmartPunctuationReceipt(this.#renderReceipt),
        blob: () => new Blob([bytes], { type: "application/json" }),
        filename: (baseName = "book-links") => `${String(baseName)}.json`,
      });
    }
    dispose() {
      const raw = this.#raw;
      this.#raw = null;
      if (raw !== null) raw.free();
    }
  }

  async function createBook(files, options = {}) {
    const prepared = prepareBookInput(files, options);
    const normalized = {
      paths: prepared.files.map((file) => file.path),
      sources: prepared.files.map((file) => file.source),
    };
    const settings = prepared.options;
    const BookClass = await loadBookClass();
    if (typeof BookClass !== "function") {
      throw new Error(
        "this WASM build lacks FmdBook; rebuild the browser package with the updated Rust source",
      );
    }
    // Inputs have already been snapshotted to preserve ownership across this
    // asynchronous load. Refuse unsupported options before native construction
    // or any mutation; do not weaken snapshot ownership to avoid that JS copy.
    requireBookOptions(BookClass.prototype, settings);
    // Editable books must retain expansion policy even before their first
    // include is authored. Old render-only packages keep their original gate.
    // Rust alone interprets directives; JavaScript never parses Markdown.
    const expand =
      settings.expandIncludes &&
      (typeof BookClass.prototype?.updateSources === "function" ||
        settings.includeSources.length > 0 ||
        normalized.sources.some((source) => source.includes("{{#include")));
    const sourceConstructor = expand ? "fromSourcesWithOptions" : "newWithSourceOptions";
    const profiledConstructor = expand ? "fromSourcesProfiled" : "newWithProfile";
    if (settings.smartPunctuation && typeof BookClass[sourceConstructor] !== "function") {
      throw updateError("UNSUPPORTED_BOOK_SMART_PUNCTUATION",
        `This WASM build lacks FmdBook.${sourceConstructor}; rebuild the matching package to select smart punctuation before source parsing`);
    }
    if (!settings.smartPunctuation && settings.profile !== undefined && typeof BookClass[profiledConstructor] !== "function") {
      throw updateError("UNSUPPORTED_BOOK_PROFILE",
        `this WASM build lacks FmdBook.${profiledConstructor}; rebuild the matching package to select the authoring dialect before source parsing`);
    }
    let raw;
    try {
      if (settings.smartPunctuation) {
        raw = expand
          ? BookClass.fromSourcesWithOptions(normalized.paths, normalized.sources,
            settings.includeSources.map(file => file.path), settings.includeSources.map(file => file.source),
            settings.profile, true)
          : BookClass.newWithSourceOptions(normalized.paths, normalized.sources, settings.profile, true);
      } else if (expand) {
        if (typeof BookClass.fromSources !== "function") {
          throw new Error(
            "this WASM build lacks FmdBook.fromSources; rebuild the matching package for book includes",
          );
        }
        const constructor = settings.profile === undefined ? "fromSources" : "fromSourcesProfiled";
        raw = BookClass[constructor](
          normalized.paths,
          normalized.sources,
          settings.includeSources.map((file) => file.path),
          settings.includeSources.map((file) => file.source),
          settings.profile,
        );
      } else {
        raw = settings.profile === undefined
          ? new BookClass(normalized.paths, normalized.sources)
          : BookClass.newWithProfile(normalized.paths, normalized.sources, settings.profile);
      }
    } catch (error) {
      // wasm-bindgen may throw plain Rust strings. Preserve a bounded reason
      // across worker diagnostics instead of reducing missing/cyclic includes
      // to an unhelpful generic rendering failure.
      if (typeof error === "string") throw new Error(error.slice(0, 2048));
      throw error;
    }
    try {
      requireBookSourcePolicy(raw, settings.smartPunctuation === true);
      requireBookOptions(raw, settings);
      if (settings.profile !== undefined) raw.setAuthoringProfile(settings.profile);
      const pdf = pdfOptionArgs(settings);
      if (pdf !== null) raw[pdfOptionMethod(settings)](...pdf);
      if (settings.htmlFontFormat !== undefined) raw.setHtmlFontFormat(settings.htmlFontFormat);
      if (settings.fontEmbedding === "full") raw.setFontEmbedding("full");
      raw.setMetadata(settings.title, settings.author, settings.lang);
      raw.setCustomCss(settings.customCss);
      raw.setTheme(settings.font, settings.darkMode);
      if (settings.appearance !== undefined) raw.setAppearance(settings.appearance);
      raw.setNavigation(settings.toc, settings.pageNumbers);
      if (settings.fontScale !== undefined) raw.setFontScale(settings.fontScale);
      if (settings.baselineGridPt !== undefined) raw.setBaselineGridPt(settings.baselineGridPt);
      for (const image of settings.images) raw.setImage(image.destination, image.bytes);
      for (const font of settings.fontAssets) {
        raw.setFont(font.slot, font.bytes);
        if (font.weight !== undefined) raw.setFontWeight(font.slot, font.weight);
      }
      requireBookSourcePolicy(raw, settings.smartPunctuation === true);
      return new BookSession(raw, settings, normalized.paths);
    } catch (error) {
      raw.free();
      if (typeof error === "string") throw new Error(error.slice(0, 2048));
      throw error;
    }
  }

  async function once(files, options, method) {
    const session = await createBook(files, options);
    try {
      return session[method]();
    } finally {
      session.dispose();
    }
  }

  return Object.freeze({
    createBook,
    renderBookPdf: (files, options) => once(files, options, "renderPdf"),
    verifyBookPdf: (files, options) => once(files, options, "verifyPdf"),
    renderBookEpub: (files, options) => once(files, options, "renderEpub"),
    renderBookSite: (files, options) => once(files, options, "renderSite"),
    renderBookChapterPreview: async (files, selected = 0, options = {}) => {
      const index = chapterPreviewIndex(selected, MAX_CHAPTERS);
      const session = await createBook(files, options);
      try {
        return session.renderChapterPreview(index);
      } finally {
        session.dispose();
      }
    },
    checkBookLinks: async (files, options) =>
      once(files, bookLinkOptions(options), "validateLinks"),
    checkBookSourceDiagnostics: async (files, options) =>
      once(files, bookLinkOptions(options), "sourceDiagnostics"),
    buildBookSearchIndex: async (files, options) =>
      once(files, bookLinkOptions(options), "searchIndex"),
  });
}

function chapterPreviewIndex(value, count) {
  if (!Number.isInteger(value) || value < 0 || value >= count) {
    throw updateError("INVALID_CHAPTER_INDEX", "Select an integer chapter index within this book's reading order.");
  }
  return value === 0 ? 0 : value;
}

/** Decode the native selected-chapter contract, not HTML or Markdown. The
 * complete navigation map has no unselected HTML and supports 4096 chapters.
 * HTML is preserved verbatim and remains untrusted: use the isolated preview
 * frame, never this decoder alone, as the browser's content-security boundary.
 */
export function parseBookChapterPreview(bytes, expectedSelected, expectedCount) {
  const invalid = () => updateError("INVALID_BOOK_PREVIEW", "The renderer returned an invalid or mismatched chapter preview.");
  const limit = () => updateError("PREVIEW_LIMIT", "This chapter exceeds the preview budget; export the book instead.");
  if (!(bytes instanceof Uint8Array)
      || Object.prototype.toString.call(bytes.buffer) !== "[object ArrayBuffer]"
      || !bytes.byteLength) throw invalid();
  if (bytes.byteLength > 64 * 1024 * 1024) throw limit();
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes));
  } catch { throw invalid(); }
  if (!value || value.schema !== "fmd-book-chapter-preview-v1"
      || !Array.isArray(value.pages) || !value.pages.length) throw invalid();
  if (value.pages.length > MAX_CHAPTERS) throw limit();
  if (!Number.isInteger(value.selected) || value.selected < 0 || value.selected >= value.pages.length
      || (expectedSelected !== undefined && value.selected !== expectedSelected)
      || (expectedCount !== undefined && value.pages.length !== expectedCount)) throw invalid();
  const text = (value, maximum) => {
    try { bookTextBytes(value, maximum); }
    catch (error) { throw error instanceof RangeError ? limit() : invalid(); }
    return value;
  };
  const paths = new Set(), sources = new Set();
  const pages = value.pages.map(page => {
    if (!page || typeof page !== "object" || Array.isArray(page)) throw invalid();
    const path = text(page.path, 255), source = text(page.source, 4096), title = text(page.title, 4096);
    // Only Rust-attested flat site names can be reader navigation targets.
    if (!path || /[\\/\x00-\x20\x7f<>:"|?*#%]/.test(path) || !path.endsWith(".html")
        || path.startsWith(".") || ["index.html", "~fmd-search.html"].includes(path)
        || !source || paths.has(path.toLowerCase()) || sources.has(source)) throw invalid();
    paths.add(path.toLowerCase());
    sources.add(source);
    return Object.freeze({ path, source, title });
  });
  const html = text(value.html, 8 * 1024 * 1024);
  return Object.freeze({ schema: "fmd-book-chapter-preview-v1", selected: value.selected,
    pages: Object.freeze(pages), html });
}
