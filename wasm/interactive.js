import { init, renderInteractiveHtml } from './franken_markdown.js';
import { bootNativeWorkspace, createNativeWorkspaceRenderer } from './interactive_runtime.mjs';
import {createWorkspacePreviewWorker} from './interactive_preview.mjs';
import {pdfPageGeometry} from './pdf_page.mjs';
import {normalizePdfRunning} from './pdf_running.mjs';
import {normalizeAppearance, normalizeAuthoringProfile, normalizeBaselineGridPt, normalizeMicrotype, normalizePdfArchival, normalizePdfTypography, validateBaselineGridFit} from './render_typography.mjs';

const MiB = 1024 * 1024;
const slots = ['body-regular', 'body-bold', 'body-italic', 'body-bold-italic', 'mono-regular'];
const fields = ['font', 'darkMode', 'title', 'lang', 'profile', 'appearance', 'customCss', 'fontScale', 'toc', 'tocDepth',
  'author', 'metadataEpochSeconds', 'pageNumbers', 'codeLineNumbers', 'pdfImages', 'fontAssets',
  'typography', 'optimalPagination', 'strictPagination', 'footnoteBacklinks', 'splitFootnotes', 'baselineGridPt',
  'microtype', 'microtypeProtrusion', 'fitToPages', 'pdfA', 'pdfAStrict', 'page', 'running'];

// Count without allocating an encoded copy. Reject unpaired surrogates rather
// than silently changing the Markdown, asset keys, or trusted binding source.
function textBytes(text, maximum, label) {
  if (typeof text !== 'string' || text.length > maximum) throw new RangeError(`${label} exceeds its UTF-8 limit`);
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit >= 0xd800 && unit <= 0xdbff) {
      const low = text.charCodeAt(++i);
      if (!(low >= 0xdc00 && low <= 0xdfff)) throw new TypeError(`${label} contains an unpaired surrogate`);
      bytes += 4;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
      throw new TypeError(`${label} contains an unpaired surrogate`);
    } else bytes += unit < 0x80 ? 1 : unit < 0x800 ? 2 : 3;
    if (bytes > maximum) throw new RangeError(`${label} exceeds its UTF-8 limit`);
  }
  return bytes;
}
function view(value, maximum, label) {
  const isView = ArrayBuffer.isView(value);
  const buffer = isView ? value.buffer : value;
  // Intrinsic branding rejects shared memory and spoofed toStringTag values.
  const size = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(buffer);
  const bytes = new Uint8Array(buffer, isView ? value.byteOffset : 0, isView ? value.byteLength : size);
  if (!bytes.length || bytes.length > maximum) throw new RangeError(`${label} has an invalid byte length`);
  return bytes;
}
function base64(bytes) {
  let out = '';
  // Chunk length must be divisible by three: concatenation then equals one
  // canonical base64 encoding, without spread/argument-count or quadratic joins.
  for (let start = 0; start < bytes.length; start += 24576) {
    const part = bytes.subarray(start, start + 24576);
    let binary = '';
    for (const byte of part) binary += String.fromCharCode(byte);
    out += btoa(binary);
  }
  return out;
}
function capture(markdown, runtime, input) {
  if (!runtime || typeof runtime !== 'object' || Array.isArray(runtime)
      || !input || typeof input !== 'object' || Array.isArray(input)) {
    throw new TypeError('Runtime and workspace options must be objects');
  }
  for (const key of Reflect.ownKeys(input)) {
    if (!fields.includes(key)) throw new TypeError(`Unsupported offline workspace option: ${String(key)}`);
  }
  // Admit and own the dialect once before source coercion, resource getters or
  // asynchronous initialization can change the caller's request.
  const profile = normalizeAuthoringProfile(input.profile);
  const palette = Object.getOwnPropertyDescriptor(input, 'appearance');
  if ((palette && !Object.hasOwn(palette, 'value')) || (!palette && 'appearance' in input)) {
    throw Object.assign(new TypeError('appearance must be an own data property'), {code: 'INVALID_OPTIONS'});
  }
  const appearance = normalizeAppearance(palette?.value);
  const css = Object.getOwnPropertyDescriptor(input, 'customCss');
  if ((css && !Object.hasOwn(css, 'value')) || (!css && 'customCss' in input))
    throw new TypeError('customCss must be an own data property');
  const customCss = css?.value;
  if (customCss !== undefined) textBytes(customCss, MiB, 'customCss');
  const source = String(markdown);
  const sourceLength = textBytes(source, 32 * MiB, 'source');
  const { bindings, wasm } = runtime;
  const moduleLength = textBytes(bindings, 4 * MiB, 'bindings');
  if (!moduleLength) throw new TypeError('bindings must contain trusted wasm-bindgen --target web JavaScript');
  const wasmView = view(wasm, 64 * MiB, 'WASM');
  if (wasmView.length < 8 || ![0, 97, 115, 109, 1, 0, 0, 0].every((byte, i) => wasmView[i] === byte)) {
    throw new TypeError('WASM must contain a version-1 WebAssembly module');
  }
  const captured = Object.fromEntries(fields.map(key => [key, key === 'profile' ? profile : key === 'appearance' ? appearance : key === 'customCss' ? customCss : input[key]]));
  const options = {
    font: captured.font ?? 'sans', darkMode: captured.darkMode ?? 'auto',
    title: captured.title, lang: captured.lang, fontScale: captured.fontScale ?? 1,
    toc: captured.toc ?? false, tocDepth: captured.tocDepth,
    author: captured.author, metadataEpochSeconds: captured.metadataEpochSeconds,
    pageNumbers: captured.pageNumbers ?? false, codeLineNumbers: captured.codeLineNumbers ?? false,
    ...(customCss === undefined ? {} : {customCss}),
    ...(profile === undefined ? {} : {profile}),
    ...(appearance === undefined ? {} : {appearance}),
  };
  const geometry = pdfPageGeometry(captured.page);
  if (geometry.length) options.pageGeometry = Array.from(geometry);
  if (captured.running !== undefined) options.running = normalizePdfRunning(captured.running);
  normalizePdfArchival(captured.pdfA, captured.pdfAStrict);
  // Validate policy while retaining omitted and explicit off/false settings in
  // saved documents, just like the standalone native workspace exporter.
  if (captured.pdfA !== undefined) options.pdfA = captured.pdfA;
  if (captured.pdfAStrict !== undefined) options.pdfAStrict = captured.pdfAStrict;
  for (const key of ['optimalPagination', 'strictPagination', 'footnoteBacklinks', 'splitFootnotes', 'microtypeProtrusion']) {
    if (captured[key] !== undefined) {
      if (typeof captured[key] !== 'boolean') throw new TypeError(key + ' must be boolean');
      options[key] = captured[key];
    }
  }
  if (captured.typography !== undefined) options.typography = normalizePdfTypography(captured.typography);
  if (captured.microtype !== undefined) options.microtype = normalizeMicrotype(captured.microtype);
  if (captured.baselineGridPt !== undefined) options.baselineGridPt = normalizeBaselineGridPt(captured.baselineGridPt);
  if (captured.fitToPages !== undefined) {
    if (!Number.isSafeInteger(captured.fitToPages) || captured.fitToPages < 1 || captured.fitToPages > 0xffffffff) {
      throw new RangeError('fitToPages must be 1..4294967295');
    }
    options.fitToPages = captured.fitToPages;
  }
  validateBaselineGridFit(options.baselineGridPt, options.fitToPages);
  if (!['sans', 'serif'].includes(options.font)) throw new TypeError('font must be sans or serif');
  if (!['auto', 'disabled'].includes(options.darkMode)) throw new TypeError('darkMode must be auto or disabled');
  if (typeof options.fontScale !== 'number' || !Number.isFinite(options.fontScale)
      || options.fontScale < 0.5 || options.fontScale > 3) throw new RangeError('fontScale must be 0.5..3');
  for (const field of ['toc', 'pageNumbers', 'codeLineNumbers']) {
    if (typeof options[field] !== 'boolean') throw new TypeError(`${field} must be boolean`);
  }
  if (options.tocDepth !== undefined && (!Number.isInteger(options.tocDepth) || options.tocDepth < 1 || options.tocDepth > 6)) {
    throw new RangeError('tocDepth must be 1..6');
  }
  if (options.metadataEpochSeconds !== undefined && (!Number.isSafeInteger(options.metadataEpochSeconds)
      || options.metadataEpochSeconds < 0)) throw new RangeError('metadataEpochSeconds must be a non-negative safe integer');
  for (const key of ['title', 'author', 'lang']) {
    if (options[key] !== undefined) textBytes(options[key], key === 'lang' ? 128 : 4096, key);
  }
  const images = captured.pdfImages ?? [], fonts = captured.fontAssets ?? [];
  // Count admission precedes entry getters, payload copies, and initialization.
  if (!Array.isArray(images) || images.length > 4096 || !Array.isArray(fonts) || fonts.length > 5) {
    throw new RangeError('A workspace supports at most 4096 images and five font slots');
  }
  const imageViews = [], fontViews = [], seenImages = new Set(), seenFonts = new Set();
  let names = 0, total = moduleLength + wasmView.length;
  for (const image of images) {
    if (!image || typeof image !== 'object') throw new TypeError('Each image must be an object');
    const {destination: rawDestination, bytes} = image;
    if (typeof rawDestination !== 'string') throw new TypeError('Image destinations must be strings');
    const destination = rawDestination.trim();
    names += textBytes(destination, 8192, 'image destination');
    if (!destination || /[\u0000-\u001f\u007f-\u009f]/u.test(destination) || seenImages.has(destination)) {
      throw new TypeError('Image destinations must be nonempty, control-free and unique after trimming');
    }
    if (names > 65536) throw new RangeError('Image destinations exceed 64 KiB');
    seenImages.add(destination);
    const data = view(bytes, 32 * MiB, 'image'); total += data.length;
    imageViews.push({destination, data});
  }
  for (const font of fonts) {
    if (!font || typeof font !== 'object') throw new TypeError('Each font must be an object');
    const {slot, bytes, weight} = font;
    if (!slots.includes(slot) || seenFonts.has(slot)) throw new TypeError('Font slots must be supported and unique');
    if (weight !== undefined && (!Number.isInteger(weight) || weight < 1 || weight > 1000)) {
      throw new RangeError('Font weight must be 1..1000');
    }
    seenFonts.add(slot);
    const data = view(bytes, 32 * MiB, 'font'); total += data.length;
    fontViews.push({slot, weight, data});
  }
  if (total > 128 * MiB) throw new RangeError('Runtime and assets exceed 128 MiB combined');
  // No await above: strings, primitives, and exact owned byte representations
  // are all fixed before the existing WASM package begins async initialization.
  const payload = {version: 1, bindings, wasm: base64(wasmView), options,
    images: imageViews.map(({destination, data}) => ({destination, bytes: base64(data)})),
    fonts: fontViews.map(({slot, weight, data}) => ({slot, weight, bytes: base64(data)})),
  };
  return {source, sourceLength, payload, wasmBytes: new Uint8Array(wasmView)};
}

/**
 * Build a zero-network HTML workspace containing trusted generated bindings,
 * their matching WASM bytes, and all supplied image/font assets. The existing
 * lightweight renderInteractiveHtml API remains unchanged.
 */
export async function renderOfflineWorkspace(markdown, runtime, options = {}) {
  const prepared = capture(markdown, runtime, options);
  await init(prepared.wasmBytes);
  // The shell is replaced by the full native preview. PDF-only settings belong
  // to the saved renderer, never to the lightweight interactive HTML API.
  const shellOptions = Object.fromEntries(['title', 'lang']
    .map(key => [key, prepared.payload.options[key]]));
  const shell = await renderInteractiveHtml(prepared.source, shellOptions);
  let html = shell.text();
  // Inspect only the compiled controller, never user source or preview text.
  // A pre-worker controller treats render() as synchronous and can save stale
  // HTML when paired with this Promise-returning preview bootstrap.
  let appStart = html.lastIndexOf('<script>\n');
  const footer = '\n</script>\n</body>\n</html>\n';
  if (appStart < 0 || !html.endsWith(footer)
      || !html.slice(appStart).includes("window.addEventListener('fmd-native-ready'")
      || !html.slice(appStart).includes('fmd-async-preview-v1')) {
    throw Object.assign(new Error('Rebuild the matching WASM package: its interactive controller lacks background preview support'),
      {code: 'UNSUPPORTED_WASM_PACKAGE'});
  }
  if (prepared.payload.options.profile !== undefined || prepared.payload.options.appearance !== undefined || prepared.payload.options.customCss) {
    // This one-shot helper has not rendered the selected native dialect yet.
    // Replace only the verified shell preview, leaving exact source and controls
    // intact. A failed native startup must not leave a different grammar visible.
    const sourceOpen = '<script type="application/json" id="fmd-raw-source">';
    const sourceStart = html.indexOf(sourceOpen), sourceEnd = html.indexOf('</script>', sourceStart + sourceOpen.length);
    const previewOpen = '<div class="fmd-content" id="fmd-content">';
    const previewClose = '</div>\n  </main>\n</div>\n';
    const previewStart = html.indexOf(previewOpen), previewEnd = html.lastIndexOf(previewClose, sourceStart);
    let sourceMatches = false;
    if (sourceStart >= 0 && sourceEnd > sourceStart && sourceEnd < appStart) {
      try { sourceMatches = JSON.parse(html.slice(sourceStart + sourceOpen.length, sourceEnd)) === prepared.source; }
      catch { /* A mismatched shell cannot authorize replacing its preview. */ }
    }
    if (!sourceMatches || previewStart < 0 || previewEnd < previewStart + previewOpen.length
        || previewEnd + previewClose.length > sourceStart) {
      throw Object.assign(new Error('Rebuild the matching WASM package: its interactive shell lacks a verified source preview'),
        {code: 'UNSUPPORTED_WASM_PACKAGE'});
    }
    const notice = prepared.payload.options.customCss
      ? '<p role="status">Preview pending: the document stylesheet will apply when the engine is ready.</p>'
      : prepared.payload.options.appearance === undefined
      ? '<p role="status">Preview pending: the selected Markdown dialect will render when the document engine is ready.</p>'
      : '<p role="status">Preview pending: the selected document appearance will render when the document engine is ready.</p>';
    html = html.slice(0, previewStart + previewOpen.length) + notice + html.slice(previewEnd);
    appStart = html.lastIndexOf('<script>\n');
  }
  const json = JSON.stringify(prepared.payload).replace(/</g, '\\u003c')
    .replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
  const bootstrap = `(${bootNativeWorkspace.toString()})(${createNativeWorkspaceRenderer.toString()}, ${createWorkspacePreviewWorker.toString()});`;
  if (/<\/script/i.test(bootstrap)) throw new Error('Unsafe native workspace bootstrap serialization');
  const extra = '<script type="application/json" id="fmd-native-runtime">' + json + '</script>\n'
    + '<script>\n' + bootstrap + '\n</script>\n';
  // Permit the bundled app/module and WASM compilation, not JavaScript eval,
  // network requests, remote fonts/images, object plugins or form submissions.
  const policy = "default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval' blob:; worker-src blob:; style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; frame-src 'self' about:; base-uri 'none'; form-action 'none'";
  let document = html.slice(0, appStart) + extra + html.slice(appStart);
  if (!document.includes('<head>')) throw new Error('Interactive HTML is missing its document head');
  document = document.replace('<head>', '<head>\n<meta http-equiv="Content-Security-Policy" content="' + policy + '">');
  const bytes = new TextEncoder().encode(document);
  if (bytes.length > 256 * MiB) throw new RangeError('Generated workspace exceeds 256 MiB');
  const output = {...shell, bytes, sourceLength: prepared.sourceLength,
    // Default-dialect shell findings do not describe a profiled document. Its
    // authoritative diagnostics become available after native preview startup.
    ...(prepared.payload.options.profile === undefined && prepared.payload.options.appearance === undefined ? {} : {diagnostics: []}),
    text() { return new TextDecoder().decode(bytes); },
    blob() { return new Blob([bytes], {type: shell.mimeType}); },
  };
  return Object.freeze(output);
}
