// Serialized into portable workspaces. Keep this function import-free; renderer
// and bindings are trusted application code, never Markdown-controlled imports.
export function createWorkspacePreviewWorker(factory, payload, configuration = {}) {
  const MiB = 1024 * 1024;
  const exportTypes = {html: 'text/html;charset=utf-8', pdf: 'application/pdf',
    epub: 'application/epub+zip', svg: 'image/svg+xml'};
  const timeoutMs = configuration.timeoutMs ?? 30000;
  if (!Number.isSafeInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 120000) {
    throw new RangeError('Preview timeout must be 1..120000 milliseconds');
  }
  const error = (code, message) => Object.assign(new Error(message), {code});
  const optionSnapshots = new WeakMap();
  function captureOptions(options) {
    const field = Object.getOwnPropertyDescriptor(options, 'appearance');
    if ((field && !Object.hasOwn(field, 'value')) || (!field && 'appearance' in options)
        || (field?.value !== undefined && !['auto', 'light', 'dark', 'charcoal',
          'high-contrast-light', 'high-contrast-dark'].includes(field.value))) {
      throw error('PREVIEW_OPTIONS', 'Invalid data-valued appearance preset');
    }
    // Workspace commits already own frozen settings. Capture absence too: a
    // host adding a palette during startup cannot change this request. Reuse
    // unchanged shallow snapshots to keep the worker's resource cache intact.
    if (Object.isFrozen(options)) return options;
    const fields = Object.getOwnPropertyDescriptors(options), keys = Reflect.ownKeys(fields);
    if (keys.some(key => !Object.hasOwn(fields[key], 'value'))) {
      throw error('PREVIEW_OPTIONS', 'Background settings must contain data properties');
    }
    const previous = optionSnapshots.get(options);
    if (previous && Reflect.ownKeys(previous).length === keys.length
        && keys.every(key => Object.hasOwn(previous, key) && Object.is(previous[key], fields[key].value))) return previous;
    const snapshot = Object.freeze(Object.fromEntries(keys.map(key => [key, fields[key].value])));
    optionSnapshots.set(options, snapshot);
    return snapshot;
  }
  function paginationReason(value) {
    const reasons = {PAGINATION_INFEASIBLE: 'infeasible', PAGINATION_BUDGET_EXCEEDED: 'budget_exceeded',
      PAGINATION_INVALID_INPUT: 'invalid_input', PAGINATION_COST_OVERFLOW: 'cost_overflow', PAGINATION_INVALID_PLAN: 'invalid_plan'};
    return value && Object.hasOwn(reasons, value.code) && value.reason === reasons[value.code]
      ? value.reason : undefined;
  }
  function collectionCode(value) {
    const codes = ['FONT_COLLECTION_NOT_COLLECTION', 'FONT_COLLECTION_UNSUPPORTED_VERSION',
      'FONT_COLLECTION_UNSUPPORTED_FACE_FORMAT', 'FONT_COLLECTION_FACE_INDEX', 'FONT_COLLECTION_MALFORMED',
      'FONT_COLLECTION_DUPLICATE_TABLE', 'FONT_COLLECTION_MISSING_TABLE', 'FONT_COLLECTION_LIMIT'];
    const code = value?.code ?? String(value?.message ?? value).split(':', 1)[0];
    return codes.includes(code) ? code : undefined;
  }
  function text(value, limit, name) {
    if (typeof value !== 'string' || value.length > limit) throw error('PREVIEW_LIMIT', name + ' exceeds its byte limit');
    let length = 0;
    for (const character of value) {
      const cp = character.codePointAt(0);
      if (cp >= 0xd800 && cp <= 0xdfff) throw error('PREVIEW_UNICODE', 'Invalid Unicode in ' + name);
      length += cp < 128 ? 1 : cp < 2048 ? 2 : cp < 65536 ? 3 : 4;
      if (length > limit) throw error('PREVIEW_LIMIT', name + ' exceeds its byte limit');
    }
    return length;
  }
  function validatePublication(bytes, format) {
    if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 256 * 1024 * 1024
        || !(bytes.buffer instanceof ArrayBuffer)) throw new Error('Invalid or oversized publication bytes');
    if (format === 'pdf' && String.fromCharCode(...bytes.subarray(0, 5)) !== '%PDF-') {
      throw new Error('Invalid PDF signature');
    }
    if (format === 'epub' && (bytes[0] !== 0x50 || bytes[1] !== 0x4b || bytes[2] !== 3 || bytes[3] !== 4)) {
      throw new Error('Invalid EPUB ZIP signature');
    }
    if (format === 'svg') {
      // Check the native XML envelope, not document-supplied markup or a second
      // SVG parser. The core remains responsible for safe SVG serialization.
      const header = new TextDecoder().decode(bytes.subarray(0, 1024));
      if (!/^\s*(?:<\?xml\s[^?]*\?>\s*)?<svg(?:\s|>)/u.test(header)) throw new Error('Invalid SVG signature');
    }
  }
  // Font tables are interpreted only by the Rust binding in the worker. The
  // host admits and owns the exact selected range before initialization yields.
  function collectionBytes(value, faceIndex) {
    if (!Number.isSafeInteger(faceIndex) || faceIndex < 0 || faceIndex >= 1024) {
      throw new RangeError('Collection face index must be an integer from 0 through 1023');
    }
    let buffer = value, offset = 0, length;
    if (ArrayBuffer.isView(value)) {
      const typed = Object.getPrototypeOf(Uint8Array.prototype);
      let getters = typed;
      try { Object.getOwnPropertyDescriptor(typed, 'buffer').get.call(value); }
      catch { getters = DataView.prototype; }
      const read = name => Object.getOwnPropertyDescriptor(getters, name).get.call(value);
      buffer = read('buffer'); offset = read('byteOffset'); length = read('byteLength');
    }
    const size = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(buffer);
    const view = new Uint8Array(buffer, offset, length ?? size);
    if (!view.length || view.length > 32 * 1024 * 1024) {
      throw new RangeError('Each font collection must contain 1 byte through 32 MiB');
    }
    return new Uint8Array(view);
  }
  function validateCollectionFace(bytes) {
    if (!(bytes instanceof Uint8Array) || bytes.length < 12 || bytes.length > 32 * 1024 * 1024
        || !(bytes.buffer instanceof ArrayBuffer) || bytes.byteOffset !== 0
        || bytes.byteLength !== bytes.buffer.byteLength) throw new Error('Invalid extracted font face');
    const tag = String.fromCharCode(...bytes.subarray(0, 4));
    if (tag !== '\x00\x01\x00\x00' && tag !== 'OTTO' && tag !== 'true') {
      throw new Error('Extracted font must be a standalone TrueType or OpenType face');
    }
  }
  // Serialized into the worker too. Bound bytes before decoding/JSON parsing;
  // report strings stay data, and additive native fields survive JSON download.
  function validateReport(bytes, kind, sourceLength, profile, appearance) {
    const invalid = () => { throw new Error('Invalid native document analysis report'); };
    if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 8 * 1024 * 1024
        || !(bytes.buffer instanceof ArrayBuffer)) invalid();
    const report = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(bytes));
    const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
    if (kind === 'search') {
      if (!object(report) || report.schema !== 'fmd-search-index-v1' || report.fullContent !== true
          || report.profile !== profile || !Array.isArray(report.entries)
          || report.entries.length > 8 * 1024 * 1024 / 32) invalid();
      for (const entry of report.entries) {
        if (!object(entry) || !['heading', 'paragraph'].includes(entry.kind)
            || typeof entry.text !== 'string' || typeof entry.anchor !== 'string'
            || (entry.kind === 'heading' && (!Number.isInteger(entry.level) || entry.level < 1 || entry.level > 6))
            || (entry.kind !== 'heading' && entry.level !== undefined)) invalid();
      }
      return report;
    }
    if (!object(report) || !Array.isArray(report.findings) || report.findings.length > 16384) invalid();
    for (const finding of report.findings) {
      if (!object(finding) || typeof finding.code !== 'string'
          || (finding.severity !== undefined && typeof finding.severity !== 'string')
          || (finding.message !== undefined && typeof finding.message !== 'string')
          || (finding.detail !== undefined && typeof finding.detail !== 'string')) invalid();
    }
    if (kind === 'stats') {
      if (report.schema !== 'fmd-document-stats-v1' || !object(report.structure)
          || typeof report.reading_ease_label !== 'string' || !Array.isArray(report.outline)
          || report.outline.length > 16384) invalid();
      for (const key of ['bytes', 'lines', 'words', 'characters', 'sentences', 'syllables',
        'reading_time_secs', 'speaking_time_secs']) {
        if (!Number.isSafeInteger(report[key]) || report[key] < 0) invalid();
      }
      for (const key of ['flesch_reading_ease', 'flesch_kincaid_grade']) {
        if (!Number.isFinite(report[key])) invalid();
      }
      if (sourceLength !== undefined && report.bytes !== sourceLength) invalid();
      for (const heading of report.outline) {
        if (!object(heading) || !Number.isInteger(heading.level) || heading.level < 1 || heading.level > 6
            || typeof heading.text !== 'string' || typeof heading.slug !== 'string') invalid();
      }
    } else {
      if (report.schema_version !== '1' || report.target !== 'pdf') invalid();
      if (kind === 'layout') {
        const count = value => Number.isSafeInteger(value) && value >= 0;
        if ((Object.hasOwn(report, 'profile') && report.profile !== profile)
            || report.appearance !== appearance
            || !count(report.page_count) || !Array.isArray(report.pages) || report.pages.length !== report.page_count
            || report.verdict !== (report.findings.length ? 'findings' : 'clean')
            || typeof report.digest !== 'string' || !/^fnv1a64:[0-9a-f]{16}$/.test(report.digest)
            || !object(report.anchors) || !count(report.anchors.resolved) || !Array.isArray(report.anchors.unresolved)
            || !report.anchors.unresolved.every(value => typeof value === 'string')
            || !report.findings.every(finding => finding.code.length && typeof finding.detail === 'string')) invalid();
        for (const [index, page] of report.pages.entries()) {
          if (!object(page) || page.number !== index + 1 || !Array.isArray(page.runs)) invalid();
          for (const run of page.runs) {
            if (!object(run) || typeof run.text !== 'string' || typeof run.kind !== 'string' || !run.kind
                || !Number.isFinite(run.x) || !Number.isFinite(run.y) || !Number.isFinite(run.size) || run.size < 0) invalid();
          }
        }
      } else if (kind !== 'accessibility') invalid();
    }
    return report;
  }
  // Worker-owned WASM and resource cache. No URLs or functions arrive in render
  // requests. A state revision replaces the renderer only after validation.
  async function serve(makeRenderer, validatePublication, exportTypes, validateReport, paginationReason, collectionBytes, validateCollectionFace, collectionCode) {
    let bindings = null, data = null, renderer = null, initialized = false;
    const report = (id, err) => self.postMessage({type: 'error', id,
      code: err?.code === 'UNSUPPORTED_WASM_PACKAGE' || paginationReason(err) ? err.code : collectionCode(err),
      reason: paginationReason(err),
      message: String(err?.message ?? err).slice(0, 2048)});
    self.onmessage = async ({data: request}) => {
      const id = request?.id;
      try {
        if (request?.type === 'init' && !initialized) {
          initialized = true;
          data = request.payload;
          const binary = atob(data.wasm), bytes = new Uint8Array(binary.length);
          for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
          const url = URL.createObjectURL(new Blob([data.bindings], {type: 'text/javascript'}));
          try {
            bindings = await import(url);
            if (typeof bindings.default !== 'function') throw new Error('Missing WASM initialization export');
            await bindings.default({module_or_path: bytes});
            renderer = makeRenderer(bindings, data);
          } finally { URL.revokeObjectURL(url); }
          self.postMessage({type: 'ready'});
        } else if (request?.type === 'font-collection' && renderer && Number.isSafeInteger(id) && id > 0) {
          if (typeof bindings.extractFontCollectionFace !== 'function') throw Object.assign(
            new Error('Font collections require matching WASM bindings with extractFontCollectionFace'),
            {code: 'UNSUPPORTED_WASM_PACKAGE'});
          const input = collectionBytes(request.bytes, request.faceIndex);
          const bytes = bindings.extractFontCollectionFace(input, request.faceIndex);
          validateCollectionFace(bytes);
          self.postMessage({type: 'result', id, operation: 'font-collection', faceIndex: request.faceIndex,
            bytes}, [bytes.buffer]);
        } else if (['render', 'export', 'analyze'].includes(request?.type) && renderer && Number.isSafeInteger(id) && id > 0) {
          if (request.state) {
            const next = {...data, options: request.state.options, images: request.state.images};
            const staged = makeRenderer(bindings, next);
            renderer = staged; data = next;
          }
          const appearance = data.options.appearance;
          if (renderer.settings?.appearance !== appearance) throw Object.assign(
            new Error('Workspace renderer did not retain the requested appearance'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
          const palette = appearance === undefined ? {} : {appearance};
          if (request.type === 'analyze') {
            if (!['stats', 'accessibility', 'layout', 'search'].includes(request.kind)) throw new Error('Unsupported analysis kind');
            if (typeof renderer.analyze !== 'function') throw Object.assign(
              new Error('Document analysis requires the matching native workspace runtime'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
            const json = renderer.analyze(request.kind, request.markdown);
            if (typeof json !== 'string' || json.length > 8 * 1024 * 1024) throw new Error('Oversized native analysis report');
            const bytes = new TextEncoder().encode(json);
            validateReport(bytes, request.kind, undefined, data.options.profile, appearance);
            self.postMessage({type: 'result', id, kind: request.kind, bytes,
              ...(request.kind === 'layout' ? {profile: data.options.profile, ...palette} : {}),
              ...(request.kind === 'search' ? {profile: data.options.profile, fullContent: true} : {}),
              mimeType: 'application/json'}, [bytes.buffer]);
          } else if (request.type === 'export') {
            const format = request.format;
            if (typeof format !== 'string' || !Object.hasOwn(exportTypes, format)) throw new Error('Unsupported export format');
            let bytes;
            if (format === 'html') {
              // Publication uses committed document settings, never viewing zoom.
              const html = renderer.html(request.markdown);
              if (typeof html !== 'string' || !html.length || html.length > 256 * 1024 * 1024) {
                throw new Error('Invalid or oversized publication HTML');
              }
              let length = 0;
              for (const character of html) {
                const cp = character.codePointAt(0);
                if (cp >= 0xd800 && cp <= 0xdfff) throw new Error('Invalid publication Unicode');
                length += cp < 128 ? 1 : cp < 2048 ? 2 : cp < 65536 ? 3 : 4;
                if (length > 256 * 1024 * 1024) throw new Error('Publication HTML exceeds its byte limit');
              }
              bytes = new TextEncoder().encode(html);
            } else {
              if (typeof renderer[format] !== 'function') throw Object.assign(
                new Error('Publication requires a matching native workspace runtime'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
              const value = renderer[format](request.markdown);
              validatePublication(value, format);
              // Never transfer a borrowed/pool/WASM buffer. Own the exact view.
              bytes = new Uint8Array(value);
            }
            const findings = renderer.diagnostics;
            if (!Array.isArray(findings) || findings.length > 4096
                || findings.some(item => !item || typeof item.message !== 'string')) {
              throw new Error('Invalid export diagnostics');
            }
            const json = JSON.stringify(findings);
            if (json.length > 1024 * 1024 || new TextEncoder().encode(json).length > 1024 * 1024) {
              throw new Error('Export diagnostics exceed their byte limit');
            }
            self.postMessage({type: 'result', id, format, bytes,
              ...palette,
              mimeType: exportTypes[format],
              diagnostics: JSON.parse(json)}, [bytes.buffer]);
          } else {
            const html = renderer.html(request.markdown, request.display);
            if (typeof html !== 'string' || !html.length || html.length > 256 * 1024 * 1024) {
              throw new Error('Invalid or oversized preview HTML');
            }
            // The result owns ordinary data, not a borrowed native result handle.
            self.postMessage({type: 'result', id, html, ...palette, diagnostics: renderer.diagnostics});
          }
        } else throw new Error('Invalid preview worker request');
      } catch (err) { report(id, err); }
    };
  }
  const source = `(${serve.toString()})(${factory.toString()}, ${validatePublication.toString()}, ${JSON.stringify(exportTypes)}, ${validateReport.toString()}, ${paginationReason.toString()}, ${collectionBytes.toString()}, ${validateCollectionFace.toString()}, ${collectionCode.toString()});`;
  let worker = null, moduleUrl = null, timer = null, started = false, closed = false;
  let active = null, queued = null, sequence = 0;
  let lastOptions = null, lastImages = null;
  const superseded = () => error('PREVIEW_SUPERSEDED', 'A newer edit superseded this preview');
  function settle(job, value, failure) {
    if (!job || job.settled) return;
    job.settled = true;
    if (failure) job.reject(job.kind ? analysisError(failure) : job.format ? exportError(failure) : failure);
    else job.resolve(value);
  }
  function analysisError(reason) {
    if (paginationReason(reason)) return reason;
    return error(String(reason?.code || 'ANALYSIS_FAILED').replace(/^(PREVIEW|EXPORT)_/, 'ANALYSIS_'),
      String(reason?.message || reason).replace(/preview|export/gi, 'analysis').slice(0, 2048));
  }
  function exportError(reason) {
    if (paginationReason(reason)) return reason;
    return error(String(reason?.code || 'EXPORT_FAILED').replace(/^PREVIEW_/, 'EXPORT_'),
      String(reason?.message || reason).replace(/preview/gi, 'export').slice(0, 2048));
  }
  function revoke() {
    if (moduleUrl !== null) { URL.revokeObjectURL(moduleUrl); moduleUrl = null; }
  }
  function stop(reason) {
    if (closed) return;
    closed = true;
    clearTimeout(timer); timer = null;
    const owned = worker; worker = null;
    if (owned) {
      owned.removeEventListener('message', receive);
      owned.removeEventListener('error', failed);
      owned.removeEventListener('messageerror', failed);
      try { owned.terminate()?.catch?.(() => {}); } catch { /* already stopped */ }
    }
    revoke();
    settle(active, null, reason); settle(queued, null, reason);
    active = null; queued = null;
  }
  function deadline() {
    clearTimeout(timer);
    timer = setTimeout(() => stop(error('PREVIEW_TIMEOUT', 'Background preview timed out; source is unchanged')), timeoutMs);
  }
  function failed(event) {
    event?.preventDefault?.();
    stop(error('PREVIEW_WORKER_FAILED', 'Background preview worker failed; source is unchanged'));
  }
  function dispatch() {
    if (!started || closed || active || !queued) return;
    active = queued; queued = null;
    const state = active.options === lastOptions && active.images === lastImages
      ? null : {options: active.options, images: active.images};
    deadline();
    try {
      if (active.collection) {
        worker.postMessage({type: 'font-collection', id: active.id, bytes: active.bytes,
          faceIndex: active.faceIndex}, [active.bytes.buffer]);
        return;
      }
      worker.postMessage({type: active.kind ? 'analyze' : active.format ? 'export' : 'render',
        kind: active.kind, format: active.format,
        id: active.id, markdown: active.markdown, display: active.display, state});
      lastOptions = active.options; lastImages = active.images;
    } catch (err) { stop(error('PREVIEW_SEND_FAILED', String(err?.message ?? err).slice(0, 2048))); }
  }
  function receive(event) {
    if (closed) return;
    const result = event.data;
    if (!started && result?.type === 'ready') {
      started = true; clearTimeout(timer); timer = null; revoke(); dispatch(); return;
    }
    if (result?.type === 'error' && !started) {
      stop(error(result.code === 'UNSUPPORTED_WASM_PACKAGE' ? result.code : 'PREVIEW_START_FAILED',
        String(result.message).slice(0, 2048))); return;
    }
    if (!started || !active || result?.id !== active.id || !['result', 'error'].includes(result?.type)) {
      stop(error('PREVIEW_PROTOCOL', 'Unexpected background preview response')); return;
    }
    clearTimeout(timer); timer = null;
    const job = active; active = null;
    if (result.type === 'error') {
      // Do not reuse a resource cache whose attempted revision was rejected.
      lastOptions = null; lastImages = null;
      const reason = job.format === 'pdf' || job.kind === 'layout' ? paginationReason(result) : undefined;
      const fontCode = job.collection ? collectionCode(result) : undefined;
      const failure = error(result.code === 'UNSUPPORTED_WASM_PACKAGE' || reason ? result.code : fontCode ?? 'PREVIEW_RENDER_FAILED',
        String(result.message).slice(0, 2048));
      if (reason) failure.reason = reason;
      settle(job, null, failure);
    } else if (!job.settled) {
      try {
        if (job.collection) {
          if (result.operation !== 'font-collection' || result.faceIndex !== job.faceIndex) {
            throw error('FONT_COLLECTION_PROTOCOL', 'Unexpected font collection selection');
          }
          try { validateCollectionFace(result.bytes); }
          catch (failure) { throw error('FONT_COLLECTION_PROTOCOL', failure.message); }
          settle(job, result.bytes);
          dispatch(); return;
        }
        if (job.kind) {
          if (result.kind !== job.kind || result.mimeType !== 'application/json'
              || (job.kind === 'layout' && result.profile !== job.options.profile)
              || (job.kind === 'layout' && result.appearance !== job.options.appearance)
              || (job.kind === 'search' && (result.profile !== job.options.profile || result.fullContent !== true))
              || !(result.bytes instanceof Uint8Array) || !(result.bytes.buffer instanceof ArrayBuffer)
              || result.bytes.byteOffset !== 0 || result.bytes.byteLength !== result.bytes.buffer.byteLength) {
            throw error('ANALYSIS_PROTOCOL', 'Invalid background analysis result');
          }
          let report;
          try { report = validateReport(result.bytes, job.kind, job.sourceLength, job.options.profile, job.options.appearance); }
          catch { throw error('ANALYSIS_PROTOCOL', 'Invalid background analysis report'); }
          settle(job, {kind: job.kind, mimeType: 'application/json', bytes: result.bytes, report,
            ...(job.kind === 'search' ? {fullContent: true,
              ...(job.options.profile === undefined ? {} : {profile: job.options.profile})} : {}),
            ...(job.kind !== 'layout' || result.appearance === undefined ? {} : {appearance: result.appearance})});
          dispatch(); return;
        }
        if (result.appearance !== job.options.appearance) {
          throw error(job.format ? 'EXPORT_PROTOCOL' : 'PREVIEW_PROTOCOL', 'Background result has a different appearance preset');
        }
        if (job.format) {
          const mime = exportTypes[job.format];
          if (result.format !== job.format || result.mimeType !== mime
              || !(result.bytes instanceof Uint8Array) || !result.bytes.length || result.bytes.length > 256 * MiB
              || !(result.bytes.buffer instanceof ArrayBuffer)
              || result.bytes.byteOffset !== 0 || result.bytes.byteLength !== result.bytes.buffer.byteLength) {
            throw error('EXPORT_PROTOCOL', 'Invalid background export result');
          }
          try { validatePublication(result.bytes, job.format); }
          catch (failure) { throw error('EXPORT_PROTOCOL', failure.message); }
          text(JSON.stringify(result.diagnostics), MiB, 'Export diagnostics');
        } else {
          text(result.html, 256 * MiB, 'Preview HTML');
          if (!result.html.length) throw error('PREVIEW_PROTOCOL', 'Empty background preview result');
        }
        if (!Array.isArray(result.diagnostics) || result.diagnostics.length > 4096) {
          throw error('PREVIEW_PROTOCOL', 'Invalid background preview result');
        }
        let length = 0;
        for (const item of result.diagnostics) {
          if (!item || typeof item.message !== 'string') throw error('PREVIEW_PROTOCOL', 'Invalid preview diagnostics');
          length += item.message.length;
          if (length > 1024 * 1024) throw error('PREVIEW_LIMIT', 'Preview diagnostics exceed their limit');
        }
        const palette = result.appearance === undefined ? {} : {appearance: result.appearance};
        settle(job, job.format ? {format: job.format, bytes: result.bytes, mimeType: result.mimeType,
          ...palette, diagnostics: result.diagnostics} : {html: result.html, ...palette, diagnostics: result.diagnostics});
      } catch (err) { settle(job, null, err); stop(err); return; }
    }
    dispatch();
  }
  function start() {
    if (worker || closed) return;
    try {
      if (configuration.workerFactory) worker = configuration.workerFactory(source);
      else {
        if (typeof Worker !== 'function') throw new Error('Workers are unavailable');
        moduleUrl = URL.createObjectURL(new Blob([source], {type: 'text/javascript'}));
        // The bootstrap has no static imports. A classic worker can dynamically
        // import the embedded bindings too, and works in portable/opaque-origin
        // contexts where module-worker startup is refused by some browsers.
        worker = new Worker(moduleUrl, {name: 'franken-markdown-preview'});
      }
      worker.addEventListener('message', receive);
      worker.addEventListener('error', failed);
      worker.addEventListener('messageerror', failed);
      deadline();
      worker.postMessage({type: 'init', payload});
    } catch (err) { stop(error('PREVIEW_START_FAILED', String(err?.message ?? err).slice(0, 2048))); }
  }
  return Object.freeze({
    get closed() { return closed; },
    get pendingOperations() { return Number(Boolean(active)) + Number(Boolean(queued)); },
    extractFontCollectionFace(bytes, faceIndex) {
      return new Promise((resolve, reject) => {
        try {
          if (closed) throw error('FONT_COLLECTION_CLOSED', 'Font collection worker is closed');
          if (active || queued) throw error('FONT_COLLECTION_BUSY', 'A document operation is already running');
          const owned = collectionBytes(bytes, faceIndex);
          queued = {id: ++sequence, collection: true, bytes: owned, faceIndex, resolve, reject, settled: false};
          start(); dispatch();
        } catch (failure) { reject(failure); }
      });
    },
    render(markdown, display, state) {
      return new Promise((resolve, reject) => {
        if (closed) { reject(error('PREVIEW_CLOSED', 'Background preview is closed')); return; }
        try {
          text(markdown, 32 * MiB, 'Workspace source');
          if (!display || !Number.isFinite(display.scale) || display.scale < 0.7 || display.scale > 2
              || ![undefined, 'light', 'dark'].includes(display.theme) || !state?.options || !Array.isArray(state.images)) {
            throw error('PREVIEW_OPTIONS', 'Invalid background preview options');
          }
          if (active?.kind || queued?.kind) throw error('ANALYSIS_BUSY', 'A document analysis is already running');
          if (active?.format || queued?.format) throw error('EXPORT_BUSY', 'A document export is already running');
          if (active?.collection || queued?.collection) throw error('FONT_COLLECTION_BUSY', 'A font collection selection is already running');
          // Admit before superseding a valid request. Resource records are private
          // committed immutable snapshots supplied by the owning workspace.
          const view = {scale: display.scale, theme: display.theme};
          const options = captureOptions(state.options);
          settle(active, null, superseded()); settle(queued, null, superseded());
          queued = {id: ++sequence, markdown, display: view, options, images: state.images, resolve, reject, settled: false};
          start(); dispatch();
        } catch (err) { reject(err); }
      });
    },
    // Use a separate client for exports so editing cannot starve an explicit
    // export. This lane has no queue: a second operation is refused, not hidden.
    exportDocument(format, markdown, state) {
      return new Promise((resolve, reject) => {
        try {
          if (closed) throw error('EXPORT_CLOSED', 'Background export is closed');
          if (typeof format !== 'string' || !Object.hasOwn(exportTypes, format) || !state?.options || !Array.isArray(state.images)) {
            throw error('EXPORT_OPTIONS', 'Invalid background export options');
          }
          text(markdown, 32 * MiB, 'Workspace source');
          if (active || queued) throw error('EXPORT_BUSY', 'A document operation is already running');
          queued = {id: ++sequence, format, markdown, options: captureOptions(state.options), images: state.images,
            resolve, reject, settled: false};
          start(); dispatch();
        } catch (err) { reject(exportError(err)); }
      });
    },
    // Explicit reports share the bounded document-operation lane. Unlike live
    // previews they cannot be superseded by another report or render request.
    analyzeDocument(kind, markdown, state) {
      return new Promise((resolve, reject) => {
        try {
          if (closed) throw error('ANALYSIS_CLOSED', 'Background analysis is closed');
          if (!['stats', 'accessibility', 'layout', 'search'].includes(kind) || !state?.options || !Array.isArray(state.images)) {
            throw error('ANALYSIS_OPTIONS', 'Invalid document analysis options');
          }
          const sourceLength = text(markdown, (kind === 'search' ? 4 : 32) * MiB, 'Workspace source');
          if (active || queued) throw error('ANALYSIS_BUSY', 'A document operation is already running');
          queued = {id: ++sequence, kind, markdown, sourceLength, options: captureOptions(state.options), images: state.images,
            resolve, reject, settled: false};
          start(); dispatch();
        } catch (err) { reject(analysisError(err)); }
      });
    },
    invalidate() {
      if (active?.collection || queued?.collection) {
        stop(error('FONT_COLLECTION_CANCELLED', 'Font collection selection was cancelled')); return;
      }
      if (active?.kind || queued?.kind) {
        stop(error('ANALYSIS_CANCELLED', 'Document analysis was cancelled')); return;
      }
      if (active?.format || queued?.format) {
        stop(error('EXPORT_CANCELLED', 'Background export was cancelled')); return;
      }
      settle(active, null, superseded()); settle(queued, null, superseded()); queued = null;
    },
    dispose() { stop(error('PREVIEW_CLOSED', 'Background preview was stopped')); },
  });
}
