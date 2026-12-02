// Packaging is independent of the generated package URL. Hosts explicitly supply
// one trusted, matching wasm-bindgen --target web JavaScript/WASM pair.
import {bootNativeWorkspace, createNativeWorkspaceRenderer} from './interactive_runtime.mjs';
import {createWorkspacePreviewWorker} from './interactive_preview.mjs';
import {pdfPageGeometry} from './pdf_page.mjs';
import {normalizePdfRunning} from './pdf_running.mjs';
import {normalizeAppearance, normalizeAuthoringProfile, normalizeBaselineGridPt, normalizeMicrotype, normalizePdfArchival, normalizePdfTypography, validateBaselineGridFit} from './render_typography.mjs';
import {createNativePdfProof} from './native_pdf_proof.mjs';
import {registerNativePdfProof} from './native_pdf_proof_ui.mjs';
import {installNativeSourceProjectDownload} from './native_source_project_ui.mjs';
import {createNativeSourceProjectCodec, readNativeSourceProject} from './native_source_project.mjs';
import {createNativeWorkspacePublisher} from './native_workspace_publisher.mjs';
import {createNativeSourceProjectOpenWorker} from './native_source_project_open_worker.mjs';
import {installNativeSourceProjectOpen} from './native_source_project_open_ui.mjs';

import {installNativeRecovery} from './native_recovery_ui.mjs';
import {createNativeRecoverySession} from './native_recovery_session.mjs';
import {createNativeRecoveryStore} from './native_recovery_store.mjs';
import {createNativeRecoveryEncoder} from './native_recovery_worker.mjs';

export {readNativeSourceProject, NATIVE_SOURCE_PROJECT_LIMITS} from './native_source_project.mjs';
const sourceProjects = createNativeSourceProjectCodec();
const publisher = createNativeWorkspacePublisher({bootNativeWorkspace, createNativeWorkspaceRenderer,
  createWorkspacePreviewWorker, createNativePdfProof, registerNativePdfProof,
  installNativeSourceProjectDownload, createNativeSourceProjectCodec,
  createNativeSourceProjectOpenWorker, installNativeSourceProjectOpen,
  installNativeRecovery, createNativeRecoverySession, createNativeRecoveryStore, createNativeRecoveryEncoder});

const MiB = 1024 * 1024;
const SLOTS = ['body-regular', 'body-bold', 'body-italic', 'body-bold-italic', 'mono-regular'];
export const NATIVE_WORKSPACE_LIMITS = Object.freeze({
  sourceBytes: 32 * MiB, wasmBytes: 64 * MiB, bindingsBytes: 4 * MiB,
  assetBytes: 32 * MiB, totalAssetBytes: 128 * MiB, imageCount: 4096,
  destinationBytes: 8192, totalDestinationBytes: 65536, outputBytes: 256 * MiB,
});

function record(value, label) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw new TypeError(`${label} must be an object`);
  }
  return value;
}

// Count UTF-8 without allocating a second copy. Reject lone surrogates rather
// than silently changing source or resource identity through TextEncoder.
function textSize(text, maximum, label) {
  if (typeof text !== 'string') throw new TypeError(`${label} must be a string`);
  if (text.length > maximum) throw new RangeError(`${label} exceeds its byte limit`);
  let size = 0;
  for (const character of text) {
    const cp = character.codePointAt(0);
    if (cp >= 0xd800 && cp <= 0xdfff) throw new TypeError(`${label} contains an unpaired surrogate`);
    size += cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4;
    if (size > maximum) throw new RangeError(`${label} exceeds its byte limit`);
  }
  return size;
}

function byteView(value, maximum, label) {
  const isView = ArrayBuffer.isView(value);
  const buffer = isView ? value.buffer : value;
  // Use the intrinsic brand: Symbol.toStringTag must not turn a SharedArrayBuffer
  // (or arbitrary object) into an apparently private ArrayBuffer.
  let size;
  try { size = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(buffer); }
  catch { throw new TypeError(`${label} must use a non-shared ArrayBuffer`); }
  // Construction checks detachment and the exact selected range (DataView too).
  const bytes = new Uint8Array(buffer, isView ? value.byteOffset : 0, isView ? value.byteLength : size);
  if (!bytes.length || bytes.length > maximum) throw new RangeError(`${label} exceeds its byte limit or is empty`);
  return bytes;
}

function base64(bytes) {
  const chunks = [];
  for (let start = 0; start < bytes.length; start += 16384) {
    chunks.push(String.fromCharCode(...bytes.subarray(start, start + 16384)));
  }
  return btoa(chunks.join(''));
}

function captureRuntime(input) {
  const {wasm, bindings} = record(input, 'runtime');
  const view = byteView(wasm, NATIVE_WORKSPACE_LIMITS.wasmBytes, 'runtime WASM');
  textSize(bindings, NATIVE_WORKSPACE_LIMITS.bindingsBytes, 'runtime bindings');
  if (!bindings.trim()) throw new TypeError('runtime bindings must not be empty');
  if (view.length < 8 || ![0, 97, 115, 109, 1, 0, 0, 0].every((b, i) => view[i] === b)) {
    throw new TypeError('runtime WASM must be a WebAssembly version-1 binary');
  }
  return {wasm: view.slice(), bindings};
}

function captureOptions(input) {
  const allowed = new Set(['font', 'darkMode', 'fontScale', 'title', 'author', 'lang', 'profile', 'appearance', 'customCss',
    'metadataEpochSeconds', 'pageNumbers', 'codeLineNumbers', 'toc', 'tocDepth',
    'pdfImages', 'fontAssets', 'allowRawHtml', 'page', 'typography', 'optimalPagination',
    'strictPagination', 'footnoteBacklinks', 'splitFootnotes', 'baselineGridPt', 'microtype', 'microtypeProtrusion', 'fitToPages', 'pdfA', 'pdfAStrict', 'running']);
  record(input, 'workspace options');
  const palette = Object.getOwnPropertyDescriptor(input, 'appearance');
  if ((palette && !Object.hasOwn(palette, 'value')) || (!palette && 'appearance' in input)) {
    throw Object.assign(new TypeError('appearance must be an own data property'), {code: 'INVALID_OPTIONS'});
  }
  const appearance = normalizeAppearance(palette?.value);
  for (const key of Object.keys(input)) if (!allowed.has(key)) {
    throw new TypeError(`Unsupported native workspace option: ${key}`);
  }
  const profile = normalizeAuthoringProfile(input.profile);
  const {font = 'sans', darkMode = 'auto', fontScale = 1, title, author, lang,
    metadataEpochSeconds, pageNumbers = false, codeLineNumbers = false,
    toc = false, tocDepth, pdfImages = [], fontAssets = [], allowRawHtml = false, page, running} = input;
  const css = Object.getOwnPropertyDescriptor(input, 'customCss');
  if ((css && !Object.hasOwn(css, 'value')) || (!css && 'customCss' in input))
    throw new TypeError('customCss must be an own data property');
  const customCss = css?.value;
  if (customCss !== undefined) textSize(customCss, MiB, 'customCss');
  const geometry = pdfPageGeometry(page);
  const pdfSettings = {};
  if (running !== undefined) pdfSettings.running = normalizePdfRunning(running);
  const {pdfA, pdfAStrict} = input;
  normalizePdfArchival(pdfA, pdfAStrict);
  if (pdfA !== undefined) pdfSettings.pdfA = pdfA;
  if (pdfAStrict !== undefined) pdfSettings.pdfAStrict = pdfAStrict;
  for (const key of ['optimalPagination', 'strictPagination', 'footnoteBacklinks', 'splitFootnotes', 'microtypeProtrusion']) {
    const value = input[key];
    if (value !== undefined) {
      if (typeof value !== 'boolean') throw new TypeError(key + ' must be boolean');
      pdfSettings[key] = value;
    }
  }
  if (input.typography !== undefined) pdfSettings.typography = normalizePdfTypography(input.typography);
  if (input.microtype !== undefined) pdfSettings.microtype = normalizeMicrotype(input.microtype);
  if (input.baselineGridPt !== undefined) pdfSettings.baselineGridPt = normalizeBaselineGridPt(input.baselineGridPt);
  if (input.fitToPages !== undefined) {
    const value = input.fitToPages;
    if (!Number.isSafeInteger(value) || value < 1 || value > 0xffffffff) throw new RangeError('fitToPages must be 1..4294967295');
    pdfSettings.fitToPages = value;
  }
  validateBaselineGridFit(pdfSettings.baselineGridPt, pdfSettings.fitToPages);
  if (!['sans', 'serif'].includes(font)) throw new TypeError('font must be sans or serif');
  if (!['auto', 'disabled'].includes(darkMode)) throw new TypeError('darkMode must be auto or disabled');
  if (!Number.isFinite(fontScale) || fontScale < 0.5 || fontScale > 3) throw new RangeError('fontScale must be from 0.5 through 3');
  if (allowRawHtml !== false) throw new TypeError('Native workspaces require safe Markdown; allowRawHtml must be false');
  for (const [value, name] of [[pageNumbers, 'pageNumbers'], [codeLineNumbers, 'codeLineNumbers'], [toc, 'toc']]) {
    if (typeof value !== 'boolean') throw new TypeError(`${name} must be a boolean`);
  }
  for (const [value, name, maximum] of [[title, 'title', 65536], [author, 'author', 65536], [lang, 'lang', 1024]]) {
    if (value !== undefined) textSize(value, maximum, name);
  }
  if (metadataEpochSeconds !== undefined && (!Number.isSafeInteger(metadataEpochSeconds) || metadataEpochSeconds < 0)) {
    throw new RangeError('metadataEpochSeconds must be a nonnegative safe integer');
  }
  if (tocDepth !== undefined && (!Number.isInteger(tocDepth) || tocDepth < 1 || tocDepth > 6)) throw new RangeError('tocDepth must be 1..6');
  // Count before looking at elements, allocating mapped arrays, or reading bytes.
  if (!Array.isArray(pdfImages) || pdfImages.length > NATIVE_WORKSPACE_LIMITS.imageCount) throw new RangeError('pdfImages must contain at most 4096 entries');
  if (!Array.isArray(fontAssets) || fontAssets.length > SLOTS.length) throw new RangeError('fontAssets must contain at most five entries');
  const keys = new Set(), slots = new Set(), images = [], fonts = [];
  let total = 0, names = 0;
  for (const item of pdfImages) {
    const {destination, bytes} = record(item, 'image asset');
    textSize(destination, NATIVE_WORKSPACE_LIMITS.destinationBytes, 'image destination');
    const key = destination.trim();
    if (!key || /[\u0000-\u001f\u007f-\u009f]/u.test(key) || keys.has(key)) throw new TypeError('Image destinations must be nonempty, unique after trimming, and control-free');
    names += textSize(key, NATIVE_WORKSPACE_LIMITS.destinationBytes, 'image destination');
    if (names > NATIVE_WORKSPACE_LIMITS.totalDestinationBytes) throw new RangeError('Image destinations exceed 64 KiB');
    keys.add(key);
    const view = byteView(bytes, NATIVE_WORKSPACE_LIMITS.assetBytes, 'image asset');
    total += view.byteLength;
    if (total > NATIVE_WORKSPACE_LIMITS.totalAssetBytes) throw new RangeError('Workspace assets exceed 128 MiB');
    images.push({destination: key, view});
  }
  for (const item of fontAssets) {
    const {slot, bytes, weight} = record(item, 'font asset');
    if (!SLOTS.includes(slot) || slots.has(slot)) throw new TypeError('Font slots must be recognized and unique');
    if (weight !== undefined && (!Number.isInteger(weight) || weight < 1 || weight > 1000)) throw new RangeError('Font weight must be an integer from 1 through 1000');
    slots.add(slot);
    const view = byteView(bytes, NATIVE_WORKSPACE_LIMITS.assetBytes, 'font asset');
    total += view.byteLength;
    if (total > NATIVE_WORKSPACE_LIMITS.totalAssetBytes) throw new RangeError('Workspace assets exceed 128 MiB');
    fonts.push({slot, weight, view});
  }
  return {
    options: {font, darkMode, fontScale, title, author, lang, metadataEpochSeconds,
      pageNumbers, codeLineNumbers, toc, tocDepth, ...pdfSettings,
      ...(customCss === undefined ? {} : {customCss}),
      ...(profile === undefined ? {} : {profile}),
      ...(appearance === undefined ? {} : {appearance}),
      ...(geometry.length ? {pageGeometry: Array.from(geometry)} : {})},
    // All admission has finished. Serialize exact views now, never caller buffers
    // or remote URLs. Stable font-slot order avoids incidental input-order drift.
    images: images.map(({destination, view}) => ({destination, bytes: base64(view)})),
    fonts: fonts.sort((a, b) => SLOTS.indexOf(a.slot) - SLOTS.indexOf(b.slot))
      .map(({slot, weight, view}) => ({slot, weight, bytes: base64(view)})),
  };
}

/** Preserve source, resources and settings without executable runtime bytes.
 * This does not initialize a renderer or grant raw-HTML/file/network authority.
 */
export function createNativeSourceProject(markdown, options = {}) {
  textSize(markdown, NATIVE_WORKSPACE_LIMITS.sourceBytes, 'workspace source');
  return sourceProjects.encode({source: markdown, ...captureOptions(options)});
}

// Internal injection seam: tests exercise packaging with explicit ABI adapters,
// rather than pretending an unavailable Rust build was executed.
export async function createWorkspaceExporterWithLoader(runtime, load) {
  const owned = captureRuntime(runtime); // Before the first asynchronous boundary.
  const encodedWasm = base64(owned.wasm);
  const bindingSource = owned.bindings;
  const engine = await load(owned);
  for (const key of ['renderInteractiveHtmlConfigured', 'renderHtmlConfiguredAdvanced', 'renderPdfConfiguredMulti']) {
    if (typeof engine?.[key] !== 'function') throw Object.assign(new Error(`Matching WASM bindings required: ${key}`), {code: 'UNSUPPORTED_WASM_PACKAGE'});
  }
  const exporter = Object.freeze({
    renderProject(input) {
      const project = readNativeSourceProject(input);
      // Project data can never replace this factory's explicitly trusted engine.
      return exporter.render(project.source, project.options);
    },
    render(markdown, options = {}) {
      textSize(markdown, NATIVE_WORKSPACE_LIMITS.sourceBytes, 'workspace source');
      const prepared = captureOptions(options);
      const payload = {version: 1, wasm: encodedWasm, bindings: bindingSource, ...prepared};
      return publisher.render(engine, markdown, payload);
    },
  });
  return exporter;
}

async function loadRuntime(owned) {
  let url, revoke = false;
  try {
    // Node cannot import blob: modules, but Blob URL identities are unique even
    // across multiple loaded copies of this exporter. A per-module counter is
    // insufficient: two package copies could otherwise reuse the same JS module
    // and silently change each other's initialized WASM instance.
    if (typeof process !== 'undefined' && process.versions?.node) {
      const identity = URL.createObjectURL(new Blob());
      URL.revokeObjectURL(identity);
      // Avoid Node's base64 data-URL decoder stack limit on large bindings.
      url = 'data:text/javascript;charset=utf-8,' + encodeURIComponent(owned.bindings) + '#' + identity;
    } else {
      url = URL.createObjectURL(new Blob([owned.bindings], {type: 'text/javascript'}));
      revoke = true;
    }
    const bindings = await import(url);
    if (typeof bindings.default !== 'function') throw new TypeError('Runtime bindings must be wasm-bindgen --target web JavaScript');
    await bindings.default({module_or_path: owned.wasm});
    return bindings;
  } finally {
    if (revoke) URL.revokeObjectURL(url);
  }
}

/** Load one explicitly supplied trusted runtime, then reuse it to export files. */
export function createNativeWorkspaceExporter(runtime) {
  return createWorkspaceExporterWithLoader(runtime, loadRuntime);
}
