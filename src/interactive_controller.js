// The renderer, optional presentation adapter and controller share one script.
// A declaration (rather than initialization-time global state) keeps this
// available to the presentation adapter earlier in that same bundle.
function fmdReadAuthoringProfile(doc) {
  const selector = 'body > script#fmd-authoring-profile';
  const node = doc.querySelector(selector);
  if (!node) return undefined; // Legacy files retain the native-default dialect.
  const invalid = reason => {
    throw Object.assign(Error('Invalid saved authoring profile: ' + reason
      + '. Markdown remains editable and downloadable.'), {code: 'FMD_INVALID_PROFILE'});
  };
  if (doc.querySelectorAll(selector).length !== 1) invalid('duplicate manifests');
  if (node.getAttribute('type') !== 'application/json') invalid('expected JSON metadata');
  if (typeof node.textContent !== 'string' || node.textContent.length > 4096) invalid('metadata exceeds its limit');
  let value;
  try { value = JSON.parse(node.textContent); }
  catch { invalid('malformed JSON'); }
  if (!value || typeof value !== 'object' || Array.isArray(value)
      || Object.keys(value).length !== 2 || !Object.hasOwn(value, 'version')
      || !Object.hasOwn(value, 'profile')) invalid('expected version and profile');
  if (value.version !== 1) invalid('unsupported version');
  if (value.profile !== 'commonmark-gfm' && value.profile !== 'gfm-plus') invalid('unknown profile');
  return value.profile;
}

// A saved workspace can reuse only the exact code that produced an illustration.
// Rows are captured once. Unusable optional metadata falls back to literal code.
function fmdWorkspaceDiagramAssets(doc) {
  const rows = [], languages = new Map();
  const selector = 'body > script#fmd-diagram-assets';
  const node = doc.querySelector(selector);
  if (node && doc.querySelectorAll?.(selector)?.length === 1
      && node.getAttribute('type') === 'application/json'
      && typeof node.textContent === 'string' && node.textContent.length <= 8 * 1024 * 1024) {
    let entries;
    try { entries = JSON.parse(node.textContent); } catch { /* optional catalog */ }
    if (Array.isArray(entries) && entries.length <= 128) {
      for (const row of entries) {
        if (!Array.isArray(row) || row.length !== 4 || !row.every(field => typeof field === 'string')) continue;
        const [lang, code, alt, svg] = row;
        if (lang.length > 128 || code.length > 65536 || alt.length > 8192
            || !svg.length || svg.length > 5592408 || svg.length % 4 || !/^[A-Za-z0-9+/]+={0,2}$/.test(svg)) continue;
        if (!languages.has(lang)) languages.set(lang, new Map());
        const fences = languages.get(lang);
        if (fences.has(code)) continue;
        rows.push(row);
        fences.set(code, row);
      }
    }
  }
  return {rows, lookup: (lang, code) => languages.get(lang)?.get(code)};
}

(function() {
  const editor = document.getElementById('fmd-editor');
  const originalSource = JSON.parse(document.querySelector('body > script#fmd-raw-source[type="application/json"]').textContent);
  // Textarea markup loses an initial newline and normalizes HTML controls.
  // Initialize from the lossless data block before computing editor statistics.
  editor.value = originalSource;
  // The textarea API itself normalizes CR and CRLF to LF. Keep untouched
  // source bytes (and exact undo) separate from that normalized editing view.
  const assetData = document.querySelector('body > script#fmd-image-assets[type="application/json"]');
  const imageAssets = new Map();
  const assetEntries = assetData ? JSON.parse(assetData.textContent) : [];
  if (Array.isArray(assetEntries)) {
    for (const entry of assetEntries) {
      if (!Array.isArray(entry) || entry.length !== 2 || typeof entry[0] !== 'string') continue;
      const key = entry[0].trim();
      // First entry owns the key. The renderer validates each value as image
      // data; a damaged binding must never silently authorize a URL fetch.
      if (!imageAssets.has(key)) imageAssets.set(key, entry[1]);
    }
  }
  const originalEditorValue = editor.value;
  let sourceAnchor = {source: originalSource, view: originalEditorValue};
  const currentSource = () => editor.value === sourceAnchor.view ? sourceAnchor.source : editor.value;
  const preview = document.getElementById('fmd-content');
  const body = document.getElementById('fmd-app-body');
  const nativePayload = document.querySelector('body > script#fmd-native-runtime[type="application/json"]');
  const recoveryHint = nativePayload ? ' — Save recovery copy retains source, settings and embedded resources without rendering.' : '';
  const candidate = Object.getOwnPropertyDescriptor(window, '__fmdNativeRuntime')?.value;
  const native = candidate?.version === 1 && typeof candidate.render === 'function'
    && typeof candidate.pdf === 'function' ? candidate : null;
  // Capture once: source edits and DOM replacement cannot change the grammar.
  // A native workspace owns its dialect in its separate runtime payload.
  const authoringProfile = (() => {
    if (native || nativePayload) return Object.freeze({value: undefined, error: null});
    try { return Object.freeze({value: fmdReadAuthoringProfile(document), error: null}); }
    catch (error) { return Object.freeze({value: undefined, error}); }
  })();
  const lineCountBadge = document.getElementById('source-line-count');
  const statsDrawer = document.querySelector('body > #stats-drawer');

  // Stats elements
  const statWords = statsDrawer.querySelector('#stat-words');
  const statChars = statsDrawer.querySelector('#stat-chars');
  const statReadTime = statsDrawer.querySelector('#stat-read-time');
  const statReadability = statsDrawer.querySelector('#stat-readability');

  const saveStatus = document.getElementById('fmd-save-status');
  const workerExports = native?.exportMode === 'worker' && typeof native.exportDocument === 'function';
  let pendingExport = null, exportRevision = 0, exportControls = null;
  const publicationFormats = Object.freeze({
    html: {mime: 'text/html;charset=utf-8', extension: 'published.html', button: 'btn-publish-html'},
    pdf: {mime: 'application/pdf', extension: 'pdf', button: 'btn-export-pdf'},
    epub: {mime: 'application/epub+zip', extension: 'epub', button: 'btn-export-epub'},
    svg: {mime: 'image/svg+xml', extension: 'svg', button: 'btn-export-svg'},
  });
  // Keep the full initial renderer output available for exact undo, including
  // diagrams and other features outside the offline JavaScript subset.
  const originalRendered = preview.innerHTML;
  const diagrams = native || nativePayload ? null : fmdWorkspaceDiagramAssets(document);
  let retainedDiagrams = diagrams?.rows;
  let lastRenderedSource = native ? null : originalSource;
  const storedScale = parseFloat(document.documentElement.style.getPropertyValue('--fmd-base')) / 16;
  let currentScale = Number.isFinite(storedScale) ? Math.min(2, Math.max(0.7, storedScale)) : 1;
  let viewMode = body.classList.contains('view-read') ? 'read' : 'split';
  let settingsBaseline = null, documentLab = null, settingsController = null;
  const isModified = () => currentSource() !== originalSource
    || (settingsBaseline !== null && JSON.stringify(native.settings) !== settingsBaseline);
  const modifiedNotice = () => isModified() ? 'Modified — download to keep changes' : '';
  const displaySettings = () => ({scale: currentScale,
    theme: document.body.classList.contains('theme-dark') ? 'dark'
      : document.body.classList.contains('theme-light') ? 'light' : undefined});

  // Update line count and stats
  function updateStats() {
    const text = editor.value;
    const lines = text.split('\n').length;
    lineCountBadge.textContent = `Lines: ${lines}`;

    const words = (text.match(/\S+/g) || []).length;
    const chars = text.length;
    const readTimeMinutes = words === 0 ? 0 : Math.max(1, Math.ceil(words / 220));

    // Syllable heuristic for Flesch score
    const sentences = Math.max(1, (text.match(/[.!?]+(\s|$)/g) || []).length);
    let syllables = 0;
    const tokens = text.toLowerCase().match(/[a-z]+/g) || [];
    for (const tok of tokens) {
      let count = (tok.match(/[aeiouy]+/g) || []).length;
      if (tok.endsWith('e') && !tok.endsWith('le') && count > 1) count--;
      syllables += Math.max(1, count);
    }
    const flesch = Math.round(206.835 - 1.015 * (words / sentences) - 84.6 * (syllables / Math.max(1, words)));
    const clampedFlesch = Math.max(0, Math.min(100, isNaN(flesch) ? 70 : flesch));

    statWords.textContent = words.toLocaleString();
    statChars.textContent = chars.toLocaleString();
    statReadTime.textContent = `${readTimeMinutes}m`;
    statReadability.textContent = `${clampedFlesch}/100`;
  }

  // fmd-async-preview-v1: one revision-aware path for debounce and Save HTML.
  // Lightweight previews remain synchronous. Native worker results must commit
  // before a revision is considered rendered or an editable file is exported.
  let debounceTimer = null, renderRevision = 0, pendingRender = null;
  let previewSuspended = false, previewComposing = false, pendingSave = null, workspaceSaveRevision = 0;
  function invalidatePreview() {
    settingsController?.cancel('Settings preflight cancelled: source or view changed; apply the current draft again.');
    renderRevision++;
    pendingRender = null;
    native?.invalidatePreview?.();
    preview.setAttribute?.('aria-busy', 'false');
    if (native?.previewMode === 'worker') lastRenderedSource = null;
  }
  function renderCurrent() {
    clearTimeout(debounceTimer); debounceTimer = null;
    updateStats();
    if (previewSuspended || previewComposing) return false;
    if (authoringProfile.error) throw authoringProfile.error;
    const source = currentSource(), display = displaySettings(), settings = native?.settings;
    const view = JSON.stringify(display);
    if (pendingRender?.source === source && pendingRender.view === view && pendingRender.settings === settings) {
      return pendingRender.promise;
    }
    if (source === lastRenderedSource) return true;
    const revision = ++renderRevision;
    const current = () => revision === renderRevision && !previewSuspended && !previewComposing
      && currentSource() === source && JSON.stringify(displaySettings()) === view && native?.settings === settings;
    const complete = committed => {
      if (committed === false || !current()) return false;
      lastRenderedSource = source;
      document.documentElement.removeAttribute('data-fmd-recovery');
      if (native) saveStatus.textContent = nativeNotice() || modifiedNotice();
      return true;
    };
    if (!native) {
      if (nativePayload) throw Error('Embedded native renderer is unavailable; the reduced parser will not be used');
      const used = new Set();
      const lookup = diagrams.rows.length ? (lang, code) => {
        const row = diagrams.lookup(lang, code);
        if (row) used.add(row);
        return row;
      } : undefined;
      preview.innerHTML = source === originalSource ? originalRendered
        : parseMarkdownClient(source, imageAssets, authoringProfile.value, undefined, lookup);
      retainedDiagrams = source === originalSource ? diagrams.rows : Array.from(used);
      return complete(true);
    }
    const result = native.render(source, preview, display, current);
    if (!result || typeof result.then !== 'function') return complete(result);
    const operation = {source, view, settings, promise: null};
    pendingRender = operation;
    preview.setAttribute?.('aria-busy', 'true');
    saveStatus.textContent = 'Rendering preview in background…';
    operation.promise = Promise.resolve(result).then(complete, error => {
      if (!current() || error?.code === 'PREVIEW_SUPERSEDED') return false;
      throw error;
    }).finally(() => {
      if (pendingRender === operation) {
        pendingRender = null;
        preview.setAttribute?.('aria-busy', 'false');
      }
    });
    return operation.promise;
  }
  function attempt(action) {
    const report = error => {
      saveStatus.textContent = 'Unable to complete: ' + String(error?.message || error).slice(0, 2048);
      if (native?.previewMode === 'worker') saveStatus.textContent += ' — Restart preview to retry; Markdown remains downloadable.';
      saveStatus.textContent += recoveryHint;
    };
    try {
      const result = action();
      if (result && typeof result.then === 'function') result.catch(report);
    } catch (error) { report(error); }
  }
  function nativeNotice(findings = native?.diagnostics ?? []) {
    return findings.length ? `Renderer diagnostics (${findings.length}): `
      + findings.slice(0, 3).map(item => String(item?.message ?? item).slice(0, 300)).join('; ') : '';
  }
  function refreshNative() {
    if (!native) return;
    invalidatePreview();
    lastRenderedSource = null;
    attempt(renderCurrent);
  }
  window.addEventListener('fmd-native-ready', refreshNative);
  window.addEventListener('fmd-native-error', event => {
    if (native || nativePayload) saveStatus.textContent = String(event.detail).slice(0, 2048) + recoveryHint;
  });
  // Also handle an engine that settled before this controller was evaluated.
  // Read currentSource at completion: typing during startup is never lost.
  if (native?.ready) native.ready.then(() => attempt(renderCurrent), error => {
    saveStatus.textContent = 'Native runtime failed: ' + String(error?.message ?? error).slice(0, 2048) + recoveryHint;
  });
  editor.addEventListener('input', () => {
    cancelDocumentExport('Export cancelled: source changed');
    documentLab?.invalidate();
    invalidatePreview();
    updateStats();
    saveStatus.textContent = modifiedNotice();
    clearTimeout(debounceTimer);
    if (!previewComposing && !previewSuspended) debounceTimer = setTimeout(() => attempt(renderCurrent), 150);
  });

  editor.addEventListener('compositionstart', () => {
    cancelDocumentExport('Export cancelled: text composition started');
    previewComposing = true;
    documentLab?.invalidate('Text composition started — analyze again when finished.');
    invalidatePreview();
    clearTimeout(debounceTimer); debounceTimer = null;
  });
  editor.addEventListener('compositionend', () => {
    previewComposing = false; invalidatePreview();
    documentLab?.refresh();
    if (!previewSuspended) debounceTimer = setTimeout(() => attempt(renderCurrent), 150);
  });

  // These are explicit local downloads, never a network upload or an implicit
  // write to browser storage. A download request is not proof the user saved it.
  const downloadUrls = new Map();
  function filename(extension) {
    let stem = Array.from(document.title || 'document').slice(0, 80).join('')
      .replace(/[<>:"/\\|?*\u0000-\u001f\u007f]/g, '_').trim().replace(/[. ]+$/, '');
    if (!stem || /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(stem)) stem = 'document';
    return stem + '.' + extension;
  }
  function download(content, mime, extension, name = filename(extension)) {
    let url = null, anchor = null;
    try {
      const blob = new Blob([content], {type: mime, endings: 'transparent'});
      url = URL.createObjectURL(blob);
      anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = name;
      anchor.hidden = true;
      document.body.appendChild(anchor);
      anchor.click();
      // Defer revocation until the browser has consumed the navigation. Keep
      // multiple downloads independent and also clean them up on page exit.
      const pendingUrl = url;
      downloadUrls.set(pendingUrl, setTimeout(() => {
        URL.revokeObjectURL(pendingUrl);
        downloadUrls.delete(pendingUrl);
      }, 30000));
      url = null;
      saveStatus.textContent = 'Download started — check your downloads';
    } finally {
      if (anchor) anchor.remove();
      if (url) URL.revokeObjectURL(url);
    }
  }
  function exportPdf() {
    if (workerExports) return exportDocument('pdf');
    if (native) {
      // Export current source through the shared PDF engine, not a print of
      // the iframe's last loaded revision. Viewing zoom is not PDF typography.
      const bytes = native.pdf(currentSource());
      download(bytes, 'application/pdf', 'pdf');
      const notice = nativeNotice();
      if (notice) saveStatus.textContent += ' — ' + notice;
    } else {
      if (nativePayload) throw Error('Embedded native renderer is unavailable; browser print is not a native PDF export');
      if (renderCurrent() !== true) throw Error('Finish editing or return to the document before printing');
      window.print();
    }
  }
  function saveMarkdown() {
    download(currentSource(), 'text/markdown;charset=utf-8', 'md');
  }
  function saveHtml() {
    if (pendingSave?.revision === renderRevision && pendingSave.saveRevision === workspaceSaveRevision) return pendingSave.promise;
    const saveRevision = ++workspaceSaveRevision;
    const source = currentSource(), rendered = renderCurrent(), revision = renderRevision;
    const save = committed => {
      if (committed === false || saveRevision !== workspaceSaveRevision || revision !== renderRevision || currentSource() !== source) return;
      serializeWorkspace(source);
    };
    if (!rendered || typeof rendered.then !== 'function') return save(rendered);
    const operation = {revision, saveRevision, promise: null};
    pendingSave = operation;
    operation.promise = rendered.then(save).finally(() => {
      if (pendingSave === operation) pendingSave = null;
    });
    return operation.promise;
  }
  // Validate before Blob/TextEncoder can replace lone surrogates. No secondary
  // UTF-8 allocation is needed to enforce the retained workspace limits.
  function workspaceTextSize(text, limit, label) {
    if (typeof text !== 'string' || text.length > limit) throw Error(label + ' exceeds its byte limit');
    let bytes = 0;
    for (let i = 0; i < text.length; i++) {
      const c = text.charCodeAt(i);
      if (c >= 0xd800 && c <= 0xdbff) {
        const low = text.charCodeAt(++i);
        if (!(low >= 0xdc00 && low <= 0xdfff)) throw Error(label + ' contains invalid Unicode');
        bytes += 4;
      } else if (c >= 0xdc00 && c <= 0xdfff) throw Error(label + ' contains invalid Unicode');
      else bytes += c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
      if (bytes > limit) throw Error(label + ' exceeds its byte limit');
    }
    return bytes;
  }
  function saveRecoveryCopy() {
    if (!nativePayload) throw Error('This workspace has no embedded native runtime to recover');
    if (previewSuspended || previewComposing) throw Error('Finish composition or return to the document before making a recovery copy');
    // This path must not call, await or cancel the failed/uninitialized renderer.
    // It snapshots committed inert data; unfinished settings stay unapplied.
    serializeWorkspace(currentSource(), true);
  }
  function serializeWorkspace(source, recovery = false) {
    const payload = nativePayload?.textContent, anchor = sourceAnchor;
    if (nativePayload) {
      workspaceTextSize(source, 32 * 1024 * 1024, 'Workspace source');
      workspaceTextSize(payload, 256 * 1024 * 1024, 'Embedded runtime');
    }
    const copy = document.documentElement.cloneNode(true);
    // Select application-owned elements, not similarly named headings in the
    // preview. Mutate only the detached copy, leaving the live source intact.
    const data = copy.querySelector('body > script#fmd-raw-source[type="application/json"]');
    const textarea = copy.querySelector('body > #fmd-app-body > #editor-pane > textarea#fmd-editor');
    data.textContent = JSON.stringify(source).replace(/</g, '\\u003c')
      .replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
    textarea.textContent = source;
    if (!native && !nativePayload) {
      // Rebuild only the illustrations still used by the saved source.
      const diagramSelector = 'body > script#fmd-diagram-assets';
      const oldDiagrams = copy.querySelectorAll?.(diagramSelector) || [];
      for (const old of oldDiagrams) old.remove();
      if (retainedDiagrams.length) {
        const manifest = document.createElement('script');
        manifest.id = 'fmd-diagram-assets'; manifest.setAttribute('type', 'application/json');
        manifest.textContent = JSON.stringify(retainedDiagrams).replace(/</g, '\\u003c');
        copy.querySelector('body').insertBefore(manifest, data);
      }
      // Preserve the captured dialect, including legacy absence, even if live
      // markup was replaced after opening. Document content is never metadata.
      const selector = 'body > script#fmd-authoring-profile';
      const first = copy.querySelector(selector);
      const manifests = copy.querySelectorAll ? copy.querySelectorAll(selector) : first ? [first] : [];
      for (const manifest of manifests) manifest.remove();
      if (authoringProfile.value !== undefined) {
        const manifest = document.createElement('script');
        manifest.id = 'fmd-authoring-profile'; manifest.setAttribute('type', 'application/json');
        manifest.textContent = JSON.stringify({version: 1, profile: authoringProfile.value});
        // The metadata must precede the executable bundle when this file opens.
        copy.querySelector('body').insertBefore(manifest, data);
      }
    }
    if (nativePayload) {
      // Do not parse or rebuild a damaged payload. Escape HTML tokenizer tokens
      // even if a host supplied unescaped JSON through textContent. For valid
      // JSON this changes encoding only, not the embedded engine/resource values.
      copy.querySelector('body > script#fmd-native-runtime[type="application/json"]').textContent = payload
        .replace(/</g, '\\u003c').replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
    }
    if (recovery) {
      const target = copy.querySelector('body > #fmd-app-body #fmd-content');
      if (!target) throw Error('Workspace preview container is missing');
      const notice = document.createElement('p'); notice.setAttribute('role', 'status');
      notice.textContent = 'Recovery copy: preview intentionally omitted. Source, committed settings and embedded resources are retained. The native engine must regenerate the preview; its previous failure may still need repair.';
      target.replaceChildren(notice); target.setAttribute('aria-busy', 'false');
      copy.setAttribute('data-fmd-recovery', '1');
    } else copy.removeAttribute('data-fmd-recovery');
    copy.querySelector('body > #stats-drawer').classList.remove('open');
    // The controller runs before dynamically appended dialogs are reparsed.
    // Persist settings JSON, not transient controls or unapplied form drafts.
    copy.querySelector('body > aside#fmd-document-lab')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-document-lab')?.remove();
    // Proofs are temporary native output, not editable workspace resources.
    // Do not serialize Blob URLs, rendered PDF viewers or proof diagnostics.
    // Project-opening findings describe a separately chosen document. Keep
    // that dialog, file details and the local draft catalog out of either
    // kind of saved HTML, including saves from the keyboard with a panel open.
    copy.querySelector('body > dialog#fmd-open-source-project')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-open-source-project')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-project-open-notice')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-source-project-controls')?.remove();
    copy.querySelector('head > style#fmd-project-open-style')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-local-recovery')?.remove();
    copy.querySelector('body > dialog#fmd-pdf-proof')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-pdf-proof')?.remove();
    copy.querySelector('head > style#fmd-pdf-proof-style')?.remove();
    copy.querySelector('body > dialog#fmd-document-settings')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-document-settings')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-source-controls')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-publish-html')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-save-recovery')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-publication-formats')?.remove();
    copy.querySelector('body > .fmd-app-header #btn-restart-preview')?.remove();
    copy.querySelector('body > .fmd-app-header #fmd-export-controls')?.remove();
    if (workerExports) copy.querySelector('body > .fmd-app-header #btn-export-pdf')?.removeAttribute('disabled');
    copy.querySelector('#editor-pane > .fmd-pane-header > #fmd-save-status').textContent = '';
    const html = '<!DOCTYPE html>\n' + copy.outerHTML;
    workspaceTextSize(html, 256 * 1024 * 1024, 'Workspace HTML');
    if (currentSource() !== source || sourceAnchor !== anchor || nativePayload?.textContent !== payload) {
      throw Error('Workspace changed during serialization; save the current revision again');
    }
    if (recovery) {
      // Supersede an earlier Save HTML waiting on a stalled preview, without
      // invoking that renderer or letting it cause a surprise later download.
      workspaceSaveRevision++; pendingSave = null;
    }
    download(html, 'text/html;charset=utf-8', recovery ? 'recovery.html' : 'html');
    if (recovery) saveStatus.textContent = 'Recovery copy download started — source and embedded resources retained; preview must be regenerated';
  }
  document.getElementById('btn-save-markdown').addEventListener('click', () => attempt(saveMarkdown));
  document.getElementById('btn-save-html').addEventListener('click', () => attempt(saveHtml));
  document.addEventListener('keydown', event => {
    if (!(event.ctrlKey || event.metaKey) || event.altKey || event.isComposing || previewComposing) return;
    const key = event.key.toLowerCase();
    if ((native || nativePayload || authoringProfile.error) && key === 'p') {
      event.preventDefault();
      if (!event.repeat) attempt(exportPdf);
      return;
    }
    if (key !== 's') return;
    event.preventDefault();
    if (!event.repeat) attempt(event.shiftKey ? saveHtml : saveMarkdown);
  });
  window.addEventListener('beforeunload', event => {
    if (isModified()) {
      event.preventDefault();
      event.returnValue = '';
    }
  });
  window.addEventListener('pagehide', () => {
    cancelDocumentExport('Export cancelled: workspace suspended');
    previewSuspended = true; invalidatePreview();
    documentLab?.invalidate('Workspace suspended — run analysis again after restoring.');
    clearTimeout(debounceTimer); debounceTimer = null;
    for (const [url, timer] of downloadUrls) {
      clearTimeout(timer);
      URL.revokeObjectURL(url);
    }
    downloadUrls.clear();
  });
  window.addEventListener('pageshow', () => {
    const resume = previewSuspended;
    previewSuspended = false; previewComposing = false;
    if (resume) refreshNative();
    documentLab?.refresh();
  });
  // Also cover the browser's own Print menu / keyboard shortcut.
  window.addEventListener('beforeprint', () => {
    if (!native) attempt(renderCurrent);
  });

  // Toolbar actions
  document.getElementById('btn-toggle-view').addEventListener('click', () => {
    if (viewMode === 'split') {
      body.classList.remove('view-split');
      body.classList.add('view-read');
      document.getElementById('view-mode-icon').textContent = '✏️';
      document.getElementById('view-mode-label').textContent = 'Edit Mode';
      viewMode = 'read';
    } else {
      body.classList.remove('view-read');
      body.classList.add('view-split');
      document.getElementById('view-mode-icon').textContent = '📖';
      document.getElementById('view-mode-label').textContent = 'Read Mode';
      viewMode = 'split';
    }
  });

  document.getElementById('btn-zoom-in').addEventListener('click', () => {
    currentScale = Math.min(2.0, currentScale + 0.1);
    document.documentElement.style.setProperty('--fmd-base', (16 * currentScale) + 'px');
    document.getElementById('btn-zoom-reset').textContent = Math.round(currentScale * 100) + '%';
    refreshNative();
  });

  document.getElementById('btn-zoom-out').addEventListener('click', () => {
    currentScale = Math.max(0.7, currentScale - 0.1);
    document.documentElement.style.setProperty('--fmd-base', (16 * currentScale) + 'px');
    document.getElementById('btn-zoom-reset').textContent = Math.round(currentScale * 100) + '%';
    refreshNative();
  });

  document.getElementById('btn-zoom-reset').addEventListener('click', () => {
    currentScale = 1.0;
    document.documentElement.style.setProperty('--fmd-base', '16px');
    document.getElementById('btn-zoom-reset').textContent = '100%';
    refreshNative();
  });

  document.getElementById('btn-theme-toggle').addEventListener('click', () => {
    if (document.body.classList.contains('theme-dark')) {
      document.body.classList.remove('theme-dark');
      document.body.classList.add('theme-light');
    } else {
      document.body.classList.remove('theme-light');
      document.body.classList.add('theme-dark');
    }
    refreshNative();
  });

  document.getElementById('btn-stats-toggle').addEventListener('click', () => {
    statsDrawer.classList.toggle('open');
    updateStats();
  });

  statsDrawer.querySelector('#btn-stats-close').addEventListener('click', () => {
    statsDrawer.classList.remove('open');
  });

  document.getElementById('btn-export-pdf').addEventListener('click', () => attempt(exportPdf));

  function installRecoveryControls() {
    if (!nativePayload) return;
    const header = document.querySelector('body > .fmd-app-header');
    const save = header?.querySelector('#btn-save-html');
    if (!save) return;
    let button = header.querySelector('#btn-save-recovery');
    if (!button) {
      button = document.createElement('button'); button.id = 'btn-save-recovery';
      button.type = 'button'; button.className = 'fmd-btn';
      button.textContent = 'Save recovery copy';
      button.title = 'Retain editable source, committed settings, images, fonts and embedded engine without rendering; the preview is intentionally omitted';
      save.parentNode.insertBefore(button, save.nextSibling);
    }
    button.disabled = false; // Available before initialization and after failure.
    button.addEventListener('click', () => attempt(saveRecoveryCopy));
    if (document.documentElement.getAttribute('data-fmd-recovery') === '1') {
      saveStatus.textContent = 'Recovery copy opened — source and embedded resources are retained; native preview is not yet generated';
    } else if (!native) saveStatus.textContent = 'Embedded native runtime is unavailable' + recoveryHint;
  }

  function installSettings() {
    if (!native || (typeof native.applySettings !== 'function' && typeof native.applySettingsAsync !== 'function')) return;
    const header = document.querySelector('body > .fmd-app-header');
    const exportButton = header?.querySelector('#btn-export-pdf');
    if (!exportButton) return;
    let button = header.querySelector('#btn-document-settings');
    if (!button) {
      button = document.createElement('button'); button.id = 'btn-document-settings';
      button.className = 'fmd-btn'; button.type = 'button'; button.textContent = 'Document settings';
      button.setAttribute('aria-haspopup', 'dialog'); button.setAttribute('aria-controls', 'fmd-document-settings');
      exportButton.parentNode.insertBefore(button, exportButton);
    }
    // Reuse any application-owned shell, rebuilding only constant controls.
    // Committed settings live in runtime JSON, never in these form fields.
    let dialog = document.querySelector('body > dialog#fmd-document-settings');
    if (!dialog) { dialog = document.createElement('dialog'); dialog.id = 'fmd-document-settings'; document.body.appendChild(dialog); }
    dialog.removeAttribute('open');
    dialog.setAttribute('aria-labelledby', 'fmd-settings-title');
    dialog.setAttribute('aria-describedby', 'fmd-settings-help');
    dialog.style.cssText = 'width:min(90vw,44rem);max-height:85vh;overflow:auto;box-sizing:border-box;padding:24px;border:1px solid var(--border-color,#aaa);border-radius:8px;background:var(--bg-primary,#fff);color:var(--fg-primary,#222)';
    dialog.innerHTML = `<form>
      <h2 id="fmd-settings-title">Document settings</h2>
      <p id="fmd-settings-help">Apply changes to native rendering. Save HTML keeps settings and resources; Save Markdown keeps source only. View zoom does not change PDF type size.</p>
      <fieldset><legend>Typography and navigation</legend><div data-grid>
        <label>Markdown dialect<select name="profile"><option value="">Default (GFM Plus)</option><option value="commonmark-gfm">CommonMark + GFM</option><option value="gfm-plus">GFM Plus</option></select></label>
        <label>Body font<select name="font"><option value="sans">Sans serif</option><option value="serif">Serif</option></select></label>
        <label>Type scale (0.5–3)<input name="fontScale" type="number" min="0.5" max="3" step="any" required></label>
        <label>Automatic appearance behavior<select name="darkMode"><option value="auto">Follow viewing preference</option><option value="disabled">Use light in automatic mode</option></select></label>
        <label>Document appearance<select name="appearance"><option value="">Renderer default</option><option value="auto">Automatic</option><option value="light">Light</option><option value="dark">Dark</option><option value="charcoal">Charcoal</option><option value="high-contrast-light">High contrast light</option><option value="high-contrast-dark">High contrast dark</option></select></label>
        <label>TOC depth<input name="tocDepth" type="number" min="1" max="6" step="1" required></label>
        <label><input name="toc" type="checkbox"> Table of contents</label>
        <label><input name="pageNumbers" type="checkbox"> PDF page numbers</label>
        <label><input name="codeLineNumbers" type="checkbox"> PDF code line numbers</label>
      </div></fieldset>
      <fieldset><legend>Document metadata</legend><div data-grid>
        <label>Title<input name="title" type="text" maxlength="65536"></label>
        <label>Author<input name="author" type="text" maxlength="65536"></label>
        <label>Language<input name="lang" type="text" maxlength="1024" placeholder="For example, en or fr"></label>
      </div></fieldset>
      <fieldset><legend>PDF paper and margins</legend>
        <p>Dimensions are points (72 points = 1 inch). Margins must leave at least 72 points of content on each axis. Paper does not paginate the HTML preview.</p>
        <div data-grid>
          <label>Paper<select name="paper"><option value="default">Renderer default (no override)</option><option value="letter">Letter</option><option value="a4">A4</option><option value="a5">A5</option><option value="legal">US Legal</option><option value="tabloid">Tabloid</option><option value="custom">Custom / saved dimensions</option></select></label>
          <label>Orientation<select name="orientation" data-page><option value="portrait">Portrait</option><option value="landscape">Landscape</option></select></label>
          <label>Width (pt)<input name="width" data-page type="number" min="144" max="14400" step="any" required></label>
          <label>Height (pt)<input name="height" data-page type="number" min="144" max="14400" step="any" required></label>
          <label>Top margin (pt)<input name="top" data-page type="number" min="0" max="14400" step="any" required></label>
          <label>Right margin (pt)<input name="right" data-page type="number" min="0" max="14400" step="any" required></label>
          <label>Bottom margin (pt)<input name="bottom" data-page type="number" min="0" max="14400" step="any" required></label>
          <label>Left margin (pt)<input name="left" data-page type="number" min="0" max="14400" step="any" required></label>
        </div>
      </fieldset>
      <fieldset><legend>PDF headers and footers</legend>
        <p id="fmd-running-help">Use {title}, {author}, {date}, {chapter}, {section}, {page}, and {pages} for document and page text. Images use an existing imported image reference. These bands appear in PDF exports; the reading preview stays continuous.</p>
        <datalist id="fmd-running-images"></datalist>
        <div data-grid>
          <label>Header left<input name="headerLeft" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label>Header center<input name="headerCenter" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label>Header right<input name="headerRight" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label><input name="headerRule" type="checkbox"> Header rule</label>
          <label>Header image reference<input name="headerImage" type="text" maxlength="4096" list="fmd-running-images" placeholder="No image"></label>
          <label>Header image position<select name="headerImagePosition"><option value="left">Left</option><option value="right">Right</option></select></label>
          <label>Header image height (pt, blank = default)<input name="headerImageHeight" type="number" min="1" max="65535" step="1" placeholder="Default"></label>
          <label>Footer left<input name="footerLeft" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label>Footer center<input name="footerCenter" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label>Footer right<input name="footerRight" type="text" maxlength="4096" aria-describedby="fmd-running-help"></label>
          <label><input name="footerRule" type="checkbox"> Footer rule</label>
          <label>Footer image reference<input name="footerImage" type="text" maxlength="4096" list="fmd-running-images" placeholder="No image"></label>
          <label>Footer image position<select name="footerImagePosition"><option value="left">Left</option><option value="right">Right</option></select></label>
          <label>Footer image height (pt, blank = default)<input name="footerImageHeight" type="number" min="1" max="65535" step="1" placeholder="Default"></label>
          <label><input name="skipFirstPage" type="checkbox"> Omit headers and footers on the first page</label>
        </div>
      </fieldset>
      <fieldset><legend>PDF typesetting</legend>
        <p>These settings affect PDF export. The HTML preview does not show page breaks. Exact page layout refuses an export when the required page constraints cannot be met.</p>
        <div data-grid>
          <label>PDF format<select name="pdfProfile"><option value="off">Standard PDF</option><option value="2b">PDF/A-2b archival</option><option value="2b-strict">PDF/A-2b archival, strict</option></select></label>
          <label>Page layout<select name="pagination"><option value="default">Standard</option><option value="optimal">Optimize page breaks</option><option value="strict">Require exact page breaks</option></select></label>
          <label><input name="footnoteBacklinks" type="checkbox"> Link PDF note numbers back to their citations</label>
          <label><input name="splitFootnotes" type="checkbox"> Continue long footnotes across page feet</label>
          <label>Microtypography<select name="microtype"><option value="disabled">Off</option><option value="expansion">Glyph expansion</option><option value="protrusion">Optical margins and glyph expansion</option></select></label>
          <label><input name="homogeneous" type="checkbox"> Smooth spacing between adjacent lines</label>
          <label><input name="antiriver" type="checkbox"> Reduce rivers of whitespace</label>
          <label><input name="pareto" type="checkbox"> Try more line-break alternatives</label>
          <label><input name="themeSpacing" type="checkbox"> Use theme spacing in PDF</label>
          <label>PDF body line height (blank = default)<input name="lineHeight" type="number" min="1" max="4" step="any" placeholder="1–4 times the font size"></label>
          <label>Horizontal table padding (em, blank = default)<input name="tableCellPaddingXEm" type="number" min="0" max="8" step="any" placeholder="0–8 em"></label>
          <label>Vertical table padding (em, blank = default)<input name="tableCellPaddingYEm" type="number" min="0" max="8" step="any" placeholder="0–8 em"></label>
          <label>Baseline grid (pt, blank = off)<input name="baselineGridPt" type="number" min="1" max="144" step="any" placeholder="Off" aria-describedby="fmd-typesetting-fit-help"></label>
          <label>Fit to pages (blank = no target)<input name="fitToPages" type="number" min="1" max="4294967295" step="1" placeholder="No target" aria-describedby="fmd-typesetting-fit-help"></label>
        </div>
        <p id="fmd-typesetting-fit-help">A baseline grid uses fixed spacing from 1 to 144 points. Page fitting adjusts type size and margins to reach a page-count target. Choose one; they cannot be combined. Continued footnotes support all page layouts and a baseline grid. Exact page layout reports a failure if its constraints cannot be met. Explicit line height or table padding uses theme spacing; enable it when changing those values.</p>
      </fieldset>
      <p data-status role="status" aria-live="polite" tabindex="-1"></p>
      <div style="display:flex;gap:12px;justify-content:flex-end"><button class="fmd-btn" type="button" data-cancel>Cancel</button><button class="fmd-btn fmd-btn-primary" type="submit">Apply settings</button></div>
    </form>`;
    for (const grid of dialog.querySelectorAll('[data-grid]')) grid.style.cssText = 'display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px';
    for (const fieldset of dialog.querySelectorAll('fieldset')) fieldset.style.cssText = 'margin:16px 0;padding:12px;border:1px solid var(--border-color,#aaa)';
    for (const input of dialog.querySelectorAll('select,input:not([type="checkbox"])')) input.style.cssText = 'display:block;width:100%;min-width:0;box-sizing:border-box;font:inherit;padding:6px;margin-top:4px';
    const form = dialog.querySelector('form'), status = form.querySelector('[data-status]');
    const field = name => form.elements.namedItem(name);
    const flags = ['toc', 'pageNumbers', 'codeLineNumbers', 'footnoteBacklinks', 'splitFootnotes'];
    const numbers = ['fontScale', 'tocDepth'];
    const texts = ['font', 'darkMode', 'title', 'author', 'lang', 'profile', 'appearance'];
    const settingsFields = [...flags, ...numbers, ...texts];
    const typographyFlags = ['homogeneous', 'antiriver', 'pareto', 'themeSpacing'];
    const typographyNumbers = ['lineHeight', 'tableCellPaddingXEm', 'tableCellPaddingYEm'];
    const pdfFields = ['pdfProfile', 'pagination', 'microtype', ...typographyFlags, ...typographyNumbers, 'baselineGridPt', 'fitToPages'];
    const runningBands = ['header', 'footer'], runningSlots = ['Left', 'Center', 'Right'];
    const runningFlags = ['headerRule', 'footerRule', 'skipFirstPage'];
    const runningFields = [...runningBands.flatMap(band =>
      [...runningSlots, 'Rule', 'Image', 'ImagePosition', 'ImageHeight'].map(suffix => band + suffix)), 'skipFirstPage'];
    const formFields = [...settingsFields, ...pdfFields, ...runningFields];
    const geometryFields = ['width', 'height', 'top', 'right', 'bottom', 'left'];
    const paperDimensions = {
      letter: [612, 792],
      a4: [210 * 72 / 25.4, 297 * 72 / 25.4],
      a5: [148 * 72 / 25.4, 210 * 72 / 25.4],
      legal: [612, 1008],
      tabloid: [792, 1224],
    };
    const raw = name => flags.includes(name) || typographyFlags.includes(name) || runningFlags.includes(name)
      ? field(name).checked : field(name).value;
    let opened = null, initial = null, applying = null, panelRevision = 0;
    const asynchronous = native.settingsMode === 'worker';
    const submit = form.querySelector('button[type="submit"]');
    const draft = () => JSON.stringify([...formFields, 'paper', 'orientation', ...geometryFields].map(raw));
    function release(operation) {
      for (const [node, disabled] of operation.buttons) node.disabled = disabled;
      submit.disabled = false; submit.textContent = 'Apply settings';
      form.setAttribute('aria-busy', 'false');
      documentLab?.refresh();
    }
    function cancelApply(message = 'Settings preflight cancelled; committed settings are unchanged.') {
      const operation = applying;
      if (!operation) return;
      // Retire ownership before terminating: late promise handlers cannot close
      // a reopened panel, clear a newer draft or restore another job's controls.
      applying = null;
      native.cancelSettings?.();
      release(operation);
      if (dialog.open) status.textContent = message;
    }
    settingsController = {cancel: cancelApply, get busy() { return applying !== null; }};
    const pageEnabled = () => {
      for (const input of form.querySelectorAll('[data-page]')) input.disabled = field('paper').value === 'default';
    };
    const orient = () => {
      const w = field('width').valueAsNumber, h = field('height').valueAsNumber;
      if ((field('orientation').value === 'portrait' && w > h) || (field('orientation').value === 'landscape' && h > w)) {
        [field('width').value, field('height').value] = [field('height').value, field('width').value];
      }
    };
    field('paper').addEventListener('change', () => {
      const paper = field('paper').value;
      if (Object.hasOwn(paperDimensions, paper)) {
        const dimensions = paperDimensions[paper];
        field('width').value = dimensions[0]; field('height').value = dimensions[1]; orient();
      }
      pageEnabled();
    });
    field('orientation').addEventListener('change', orient);
    for (const name of ['width', 'height']) field(name).addEventListener('input', () => {
      field('paper').value = 'custom';
      field('orientation').value = field('width').valueAsNumber > field('height').valueAsNumber ? 'landscape' : 'portrait';
    });
    button.disabled = true;
    function enable() {
      if (!native.settings) return;
      if (settingsBaseline === null) settingsBaseline = JSON.stringify(native.settings);
      button.disabled = false;
    }
    enable();
    if (native.ready) native.ready.then(enable, () => {});
    button.addEventListener('click', () => attempt(() => {
      if (button.disabled || dialog.open || previewSuspended || previewComposing) return;
      panelRevision++;
      opened = native.settings;
      if (!opened) throw Error('Native renderer is not ready');
      for (const name of flags) field(name).checked = opened[name];
      for (const name of numbers) field(name).value = opened[name] ?? (name === 'tocDepth' ? 3 : 1);
      for (const name of texts) field(name).value = opened[name] ?? '';
      for (const name of typographyFlags) field(name).checked = opened.typography?.[name] === true;
      for (const name of typographyNumbers) field(name).value = opened.typography?.[name] ?? '';
      field('pdfProfile').value = opened.pdfA === '2b' ? opened.pdfAStrict ? '2b-strict' : '2b' : 'off';
      field('pagination').value = opened.strictPagination ? 'strict' : opened.optimalPagination ? 'optimal' : 'default';
      // The expansion token is applied after the legacy protrusion scalar by
      // the native ABI, so an explicit expansion mode wins over that alias.
      field('microtype').value = opened.microtype === 'expansion' ? 'expansion'
        : opened.microtypeProtrusion ? 'protrusion' : opened.microtype ?? 'disabled';
      field('baselineGridPt').value = opened.baselineGridPt > 0 ? opened.baselineGridPt : '';
      field('fitToPages').value = opened.fitToPages ?? '';
      for (const name of runningBands) {
        const band = opened.running?.[name];
        for (const suffix of runningSlots) field(name + suffix).value = band?.[suffix.toLowerCase()] ?? '';
        field(name + 'Rule').checked = band?.rule === true;
        field(name + 'Image').value = band?.image?.dest ?? '';
        field(name + 'ImagePosition').value = band?.image?.position ?? 'left';
        field(name + 'ImageHeight').value = band?.image?.heightPt ?? '';
      }
      field('skipFirstPage').checked = opened.running?.skipFirstPage === true;
      const imageList = form.querySelector('#fmd-running-images');
      imageList.replaceChildren(...(native.imageAssets ?? []).map(image => {
        const option = document.createElement('option'); option.value = image.destination; return option;
      }));
      initial = Object.fromEntries(formFields.map(name => [name, raw(name)]));
      const geometry = opened.pageGeometry ?? [612, 792, 72, 72, 72, 72];
      geometryFields.forEach((name, i) => { field(name).value = geometry[i]; });
      field('paper').value = opened.pageGeometry ? 'custom' : 'default';
      field('orientation').value = geometry[0] > geometry[1] ? 'landscape' : 'portrait';
      pageEnabled(); status.textContent = ''; dialog.showModal();
    }));
    form.querySelector('[data-cancel]').addEventListener('click', () => {
      cancelApply(); dialog.close();
    });
    dialog.addEventListener('cancel', () => cancelApply());
    dialog.addEventListener('close', () => {
      // A close event is queued. It may arrive after a new showModal().
      if (!dialog.open) cancelApply();
    });
    for (const event of ['input', 'change']) form.addEventListener(event, () => {
      if (applying) cancelApply('Settings draft changed; apply again to render the new draft.');
      else status.textContent = '';
    });
    function applied(patch, source, display) {
      documentLab?.invalidate('Document settings changed — run analysis again.');
      // The runtime already atomically published the preview and saved options.
      // Retire old preview continuations without cancelling this completed job.
      renderRevision++; pendingRender = null;
      preview.setAttribute?.('aria-busy', 'false');
      clearTimeout(debounceTimer); debounceTimer = null;
      lastRenderedSource = currentSource() === source && JSON.stringify(displaySettings()) === display ? source : null;
      if (Object.hasOwn(patch, 'title')) {
        document.title = native.settings.title ?? 'FrankenMarkdown Document';
        const title = header.querySelector('.fmd-title'); if (title) title.textContent = document.title;
      }
      if (Object.hasOwn(patch, 'lang')) document.documentElement.lang = native.settings.lang ?? 'en';
      saveStatus.textContent = 'Settings applied — Save HTML to keep document settings';
      const notice = nativeNotice(); if (notice) saveStatus.textContent += ' — ' + notice;
      updateStats();
      if (lastRenderedSource === null) attempt(renderCurrent);
      dialog.close();
    }
    function failed(error) {
      if (!dialog.open) return;
      status.textContent = 'Settings not applied: ' + String(error?.message ?? error).slice(0, 2048);
      status.focus();
    }
    form.addEventListener('submit', event => {
      event.preventDefault();
      if (applying || !form.reportValidity()) return;
      let operation = null;
      try {
        if (!dialog.open || previewSuspended || previewComposing) throw Error('Settings are suspended; retry after returning to the document');
        if (pendingExport || documentLab?.busy || native.exportPending || native.settingsPending) {
          throw Error('Finish or cancel the current document operation before applying settings');
        }
        if (!opened || native.settings !== opened) throw Error('Document settings changed while this panel was open; reopen it before applying');
        const patch = {};
        // Compare actual displayed values. Unedited metadata remains byte-exact
        // even when an input normalizes newlines; omitted values stay omitted.
        for (const name of settingsFields) if (raw(name) !== initial[name]) {
          patch[name] = flags.includes(name) ? raw(name) : numbers.includes(name) ? field(name).valueAsNumber
            : ['title', 'author', 'lang', 'profile', 'appearance'].includes(name) && raw(name) === '' ? undefined : raw(name);
        }
        for (const name of typographyFlags) if (raw(name) !== initial[name]) {
          // Keep unedited and omitted nested switches exactly as saved. The
          // runtime captures the fresh object before starting its preflight.
          patch.typography ??= {...opened.typography};
          patch.typography[name] = raw(name);
        }
        for (const name of typographyNumbers) if (raw(name) !== initial[name]) {
          patch.typography ??= {...opened.typography};
          if (raw(name) === '') delete patch.typography[name];
          else patch.typography[name] = field(name).valueAsNumber;
        }
        if (raw('pdfProfile') !== initial.pdfProfile) {
          const profile = raw('pdfProfile');
          if (!['off', '2b', '2b-strict'].includes(profile)) throw Error('Choose a supported PDF format');
          patch.pdfA = profile === 'off' ? 'off' : '2b';
          patch.pdfAStrict = profile === '2b-strict';
        }
        if (raw('pagination') !== initial.pagination) {
          patch.optimalPagination = raw('pagination') !== 'default';
          patch.strictPagination = raw('pagination') === 'strict';
        }
        if (raw('microtype') !== initial.microtype) {
          patch.microtype = raw('microtype');
          // The saved alias also enables protrusion. An explicit new choice
          // must be able to turn it off, while a no-op preserves its spelling.
          if (opened.microtypeProtrusion) patch.microtypeProtrusion = false;
        }
        for (const name of ['baselineGridPt', 'fitToPages']) if (raw(name) !== initial[name]) {
          patch[name] = raw(name) === '' ? undefined : field(name).valueAsNumber;
        }
        if (raw('baselineGridPt') !== '' && raw('fitToPages') !== '') {
          throw Error('A fixed baseline grid and a page-count target cannot be combined. Clear one value before applying settings.');
        }
        if (runningFields.some(name => raw(name) !== initial[name])) {
          const running = {...opened.running};
          for (const name of runningBands) {
            const names = [...runningSlots, 'Rule', 'Image', 'ImagePosition', 'ImageHeight'].map(suffix => name + suffix);
            if (!names.some(key => raw(key) !== initial[key])) continue;
            const band = {...opened.running?.[name]};
            for (const suffix of runningSlots) if (raw(name + suffix) !== initial[name + suffix])
              band[suffix.toLowerCase()] = raw(name + suffix);
            if (raw(name + 'Rule') !== initial[name + 'Rule']) band.rule = raw(name + 'Rule');
            if (['Image', 'ImagePosition', 'ImageHeight'].some(suffix => raw(name + suffix) !== initial[name + suffix])) {
              const dest = raw(name + 'Image');
              if (!dest.trim()) {
                // Clearing the reference removes the image as one setting.
                // Position/height drafts alone cannot create an empty image.
                if (dest === initial[name + 'Image']) throw Error('Choose an image reference before setting its position or height');
                delete band.image;
              } else {
                const image = {...band.image, dest};
                if (raw(name + 'ImagePosition') !== initial[name + 'ImagePosition']) image.position = raw(name + 'ImagePosition');
                if (raw(name + 'ImageHeight') !== initial[name + 'ImageHeight'])
                  image.heightPt = raw(name + 'ImageHeight') === '' ? undefined : field(name + 'ImageHeight').valueAsNumber;
                band.image = image;
              }
            }
            running[name] = band;
          }
          if (raw('skipFirstPage') !== initial.skipFirstPage) running.skipFirstPage = raw('skipFirstPage');
          patch.running = running;
        }
        const geometry = field('paper').value === 'default' ? undefined : geometryFields.map(name => field(name).valueAsNumber);
        if (JSON.stringify(geometry) !== JSON.stringify(opened.pageGeometry)) patch.pageGeometry = geometry;
        if (!Object.keys(patch).length) { dialog.close(); return; }
        if (asynchronous && (typeof native.applySettingsAsync !== 'function' || typeof native.cancelSettings !== 'function')) {
          throw Object.assign(Error('Background settings require a matching workspace runtime; rebuild the embedded package'), {code: 'UNSUPPORTED_WASM_PACKAGE'});
        }
        const source = currentSource(), view = displaySettings(), display = JSON.stringify(view);
        invalidatePreview();
        clearTimeout(debounceTimer); debounceTimer = null;
        if (!asynchronous) {
          // Only explicitly synchronous/legacy runtimes use this path. A worker
          // failure must never retry the same heavy render on the UI thread.
          native.applySettings(patch, source, preview, view);
          applied(patch, source, display);
          return;
        }
        // fmd-async-settings-v1: capture both values and event revisions. Silent
        // form/source mutations and edit/undo round trips cannot retarget a job.
        operation = {source, anchor: sourceAnchor, draft: draft(), display,
          panel: panelRevision, settings: opened, buttons: []};
        applying = operation;
        for (const id of [button.id, ...Object.values(publicationFormats).map(spec => spec.button)]) {
          const node = header.querySelector('#' + id);
          if (node) { operation.buttons.push([node, node.disabled]); node.disabled = true; }
        }
        submit.disabled = true; submit.textContent = 'Checking settings…';
        form.setAttribute('aria-busy', 'true');
        status.textContent = 'Rendering settings in background… Cancel or edit the draft to stop; committed settings are unchanged.';
        const current = () => applying === operation && dialog.open && panelRevision === operation.panel
          && !previewSuspended && !previewComposing
          && sourceAnchor === operation.anchor && currentSource() === source
          && draft() === operation.draft && JSON.stringify(displaySettings()) === display;
        // Call now, not from a later microtask: the runtime reserves its shared
        // export/settings/analysis slot before another action can be admitted.
        const result = native.applySettingsAsync(patch, source, preview, view,
          () => current() && native.settings === operation.settings);
        if (!result || typeof result.then !== 'function') throw Error('Background settings returned no completion promise');
        documentLab?.refresh();
        Promise.resolve(result).then(committed => {
          if (!current() || native.settings !== committed) {
            throw Error('Source, view or draft changed; apply the current settings again');
          }
          applying = null; release(operation);
          applied(patch, source, display);
        }).catch(error => {
          if (applying !== operation) return;
          applying = null;
          native.cancelSettings(); release(operation); failed(error);
        });
      } catch (error) {
        if (operation && applying === operation) {
          applying = null; native.cancelSettings?.(); release(operation);
        }
        failed(error);
      }
    });
  }

  function installPreviewControls() {
    if (native?.previewMode !== 'worker' || typeof native.restartPreview !== 'function') return;
    const header = document.querySelector('body > .fmd-app-header');
    const exportButton = header?.querySelector('#btn-export-pdf');
    if (!exportButton) return;
    let button = header.querySelector('#btn-restart-preview');
    if (!button) {
      button = document.createElement('button'); button.id = 'btn-restart-preview';
      button.type = 'button'; button.className = 'fmd-btn'; button.textContent = 'Restart preview';
      button.title = 'Stop background rendering and retry the current source; edits and resources are preserved';
      exportButton.parentNode.insertBefore(button, exportButton);
    }
    button.disabled = !!native.ready;
    if (native.ready) native.ready.then(ready => { button.disabled = ready !== true; }, () => {});
    button.addEventListener('click', () => attempt(() => {
      if (button.disabled || previewSuspended || previewComposing) return;
      native.restartPreview();
      refreshNative();
    }));
  }

  function installPublishing() {
    if (!native || typeof native.html !== 'function') return;
    const header = document.querySelector('body > .fmd-app-header');
    const exportButton = header?.querySelector('#btn-export-pdf');
    if (!exportButton) return;
    let button = header.querySelector('#btn-publish-html');
    if (!button) {
      button = document.createElement('button'); button.id = 'btn-publish-html';
      button.type = 'button'; button.className = 'fmd-btn'; button.textContent = 'Publish HTML';
      button.title = 'Download a native HTML document without the editor or WASM runtime; use Save HTML to keep an editable workspace';
      exportButton.parentNode.insertBefore(button, exportButton);
    }
    button.disabled = !!native.ready;
    if (native.ready) native.ready.then(ready => { button.disabled = ready !== true; }, () => {});
    button.addEventListener('click', () => attempt(() => {
      if (button.disabled) return;
      if (workerExports) return exportDocument('html');
      const source = currentSource(), settings = native.settings;
      // Do not flush or scrape the preview. Publication renders current source
      // independently, so pending edits, view zoom and draft controls cannot
      // silently publish an old revision or a different document configuration.
      const html = native.html(source);
      if (typeof html !== 'string' || html.length === 0) throw Error('Native HTML publishing returned an invalid document');
      if (currentSource() !== source || native.settings !== settings) {
        throw Error('Document changed during HTML publishing; publish the current revision again');
      }
      download(html, 'text/html;charset=utf-8', 'published.html');
      const notice = nativeNotice(); if (notice) saveStatus.textContent += ' — ' + notice;
    }));
  }

  function installPublicationFormats() {
    if (!workerExports) return;
    const header = document.querySelector('body > .fmd-app-header');
    const pdf = header?.querySelector('#btn-export-pdf');
    if (!pdf) return;
    let controls = header.querySelector('#fmd-publication-formats');
    if (!controls) {
      controls = document.createElement('span'); controls.id = 'fmd-publication-formats';
      pdf.parentNode.insertBefore(controls, pdf);
    }
    controls.style.cssText = 'display:inline-flex;gap:8px;flex-shrink:0';
    controls.replaceChildren();
    // No new engine requirement for older portable workspaces. Read advertised
    // native capabilities only after initialization, not from document markup.
    const install = () => {
      for (const format of ['epub', 'svg']) {
        if (!native.exportFormats?.includes(format)) continue;
        const spec = publicationFormats[format];
        if (controls.querySelector('#' + spec.button)) continue;
        const button = document.createElement('button');
        button.id = spec.button; button.type = 'button'; button.className = 'fmd-btn';
        button.textContent = 'Export ' + format.toUpperCase();
        button.title = format === 'epub'
          ? 'Download a native EPUB with document typography, navigation and embedded resources'
          : 'Download a continuous native SVG with document typography and embedded resources; PDF paper settings do not apply';
        button.addEventListener('click', () => attempt(() => {
          if (!button.disabled) return exportDocument(format);
        }));
        if (pendingExport) { pendingExport.buttons.push([button, false]); button.disabled = true; }
        controls.appendChild(button);
      }
      controls.hidden = controls.childElementCount === 0;
      controls.style.display = controls.hidden ? 'none' : 'inline-flex';
    };
    install();
    if (native.ready) native.ready.then(ready => { if (ready === true) install(); }, () => {});
  }

  // fmd-async-export-v1: current-revision publications never wait for or scrape
  // the preview. Capture source and settings, then recheck immediately before
  // downloading. Viewing zoom/theme does not change an export request.
  function releaseExportControls(operation) {
    for (const [button, disabled] of operation.buttons) button.disabled = disabled;
    if (exportControls) { exportControls.cancel.hidden = true; exportControls.cancel.style.display = 'none'; }
    documentLab?.refresh();
  }
  function cancelDocumentExport(message) {
    exportRevision++;
    const operation = pendingExport;
    if (!operation) return;
    pendingExport = null;
    native.cancelExport();
    releaseExportControls(operation);
    if (exportControls) exportControls.status.textContent = message;
  }
  function exportDocument(format) {
    if (!Object.hasOwn(publicationFormats, format)) throw Error('Unsupported publication format');
    if (documentLab?.busy || settingsController?.busy || native.settingsPending) throw Error('Finish or cancel document analysis or settings before exporting');
    if (previewSuspended || previewComposing) return;
    if (pendingExport) return pendingExport.promise;
    const source = currentSource(), settings = native.settings, revision = exportRevision;
    const operation = {buttons: [], promise: null};
    pendingExport = operation;
    documentLab?.refresh();
    const current = () => pendingExport === operation && revision === exportRevision
      && !previewSuspended && !previewComposing && currentSource() === source && native.settings === settings;
    const {extension, mime} = publicationFormats[format], name = filename(extension);
    const label = format.toUpperCase();
    const header = document.querySelector('body > .fmd-app-header');
    for (const {button: id} of Object.values(publicationFormats)) {
      const button = header?.querySelector('#' + id);
      if (button) { operation.buttons.push([button, button.disabled]); button.disabled = true; }
    }
    if (exportControls) {
      exportControls.cancel.hidden = false; exportControls.cancel.style.display = '';
      exportControls.status.textContent = 'Preparing ' + label + ' in background…';
    }
    operation.promise = Promise.resolve().then(() => {
      if (!current()) return null;
      return native.exportDocument(format, source, current);
    }).then(result => {
      if (!current()) throw Object.assign(Error('Document changed during export'), {code: 'EXPORT_CANCELLED'});
      if (!result || result.format !== format || result.mimeType !== mime || !(result.bytes instanceof Uint8Array) || !result.bytes.length) {
        throw Error('Native export returned an invalid document');
      }
      download(result.bytes, mime, extension, name);
      if (exportControls) {
        exportControls.status.textContent = label + ' download started — check your downloads';
        const notice = nativeNotice(result.diagnostics);
        if (notice) exportControls.status.textContent += ' — ' + notice;
      }
    }).catch(error => {
      if (pendingExport !== operation) return; // A cancelled job cannot replace newer status.
      if (exportControls) exportControls.status.textContent = !current() || error?.code === 'EXPORT_CANCELLED'
        ? 'Export cancelled: document changed; export the current revision again'
        : 'Export failed: ' + String(error?.message ?? error).slice(0, 2048) + ' — retry export; source is unchanged';
    }).finally(() => {
      if (pendingExport === operation) {
        pendingExport = null;
        releaseExportControls(operation);
      }
    });
    return operation.promise;
  }
  function installExportControls() {
    if (!workerExports) return;
    const header = document.querySelector('body > .fmd-app-header');
    const pdf = header?.querySelector('#btn-export-pdf');
    if (!pdf) return;
    let controls = header.querySelector('#fmd-export-controls');
    if (!controls) {
      controls = document.createElement('span'); controls.id = 'fmd-export-controls';
      pdf.parentNode.insertBefore(controls, pdf.nextSibling);
    }
    controls.style.cssText = 'display:inline-flex;align-items:center;gap:8px;flex-shrink:0';
    controls.replaceChildren();
    const cancel = document.createElement('button'), status = document.createElement('span');
    cancel.id = 'btn-cancel-export'; cancel.type = 'button'; cancel.className = 'fmd-btn';
    cancel.textContent = 'Cancel export'; cancel.hidden = true; cancel.style.display = 'none';
    cancel.title = 'Stop the export worker without changing source, settings, resources or preview';
    status.id = 'fmd-export-status'; status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite');
    status.style.cssText = 'max-width:26em;white-space:normal;font-size:12px';
    controls.appendChild(cancel); controls.appendChild(status);
    exportControls = {cancel, status};
    cancel.addEventListener('click', () => cancelDocumentExport('Export cancelled — source and resources are unchanged'));
  }

  function installSourceFiles() {
    if (typeof FileReader !== 'function') return;
    const header = document.querySelector('body > .fmd-app-header');
    const saveButton = header?.querySelector('#btn-save-markdown');
    if (!saveButton) return;
    // Source-only replacement deliberately retains this workspace's settings
    // and explicitly embedded resources. A filename grants no asset/file access.
    let controls = header.querySelector('#fmd-source-controls');
    if (!controls) {
      controls = document.createElement('span'); controls.id = 'fmd-source-controls';
      saveButton.parentNode.insertBefore(controls, saveButton);
    }
    controls.style.cssText = 'display:inline-flex;gap:8px;flex-shrink:0';
    controls.replaceChildren();
    const open = document.createElement('button'), undo = document.createElement('button');
    for (const button of [open, undo]) { button.className = 'fmd-btn'; button.type = 'button'; controls.appendChild(button); }
    open.id = 'btn-open-markdown'; open.textContent = 'Open Markdown';
    open.title = 'Replace source from a UTF-8 Markdown file; retain document settings and embedded resources';
    undo.id = 'btn-undo-source-open'; undo.textContent = 'Undo source replacement';
    undo.title = 'Restore the preceding source, before further source edits'; undo.disabled = true;
    const picker = document.createElement('input'); picker.id = 'fmd-source-picker';
    picker.type = 'file'; picker.accept = '.md,.markdown,.txt,text/markdown,text/plain'; picker.hidden = true;
    controls.appendChild(picker);
    const maximum = 32 * 1024 * 1024;
    let revision = 0, composing = false, suspended = false, pending = null, previous = null, ownInput = null;
    let accessObserver = null;
    const editable = () => !suspended && !composing && !editor.readOnly && !editor.disabled && editor.isConnected !== false;
    function updateButtons() {
      open.disabled = !editable() || pending !== null;
      undo.disabled = open.disabled || previous === null;
      // The pending operation still needs its picker to deliver a selection.
      picker.disabled = !editable();
    }
    function accessChanged(records) {
      const affected = records.some(record => record.type === 'attributes'
        || [...record.removedNodes, ...record.addedNodes].some(node => node === editor || node.contains?.(editor)));
      if (!affected) return;
      revision++; previous = null; cancel(); updateButtons();
    }
    function observeAccess() {
      // Mutation callbacks run later. Drain their records at action/publication
      // boundaries too, so a lock or detach followed by a same-task restoration
      // cannot revive a read or Undo belonging to the preceding editor state.
      if (accessObserver) accessChanged(accessObserver.takeRecords());
    }
    function finish(operation) {
      if (pending !== operation) return;
      pending = null; picker.value = ''; updateButtons();
    }
    function cancel() {
      const operation = pending;
      if (!operation) return;
      // Invalidate first: abort events and late picker/read callbacks cannot
      // release or publish a newer operation started by another user gesture.
      pending = null;
      operation.cancelRead?.();
      picker.value = ''; updateButtons();
      saveStatus.textContent = modifiedNotice() || 'Source opening cancelled';
    }
    function check(operation) {
      observeAccess();
      if (pending !== operation || !editable() || revision !== operation.revision
          || editor.value !== operation.view || sourceAnchor !== operation.anchor) {
        throw Error('Source changed or editing access ended while opening the file; select it again to replace the current source');
      }
    }
    function boundedSource(text) {
      if (typeof text !== 'string' || text.length > maximum) throw Error('Source exceeds 32 MiB');
      let size = 0;
      for (const char of text) {
        const cp = char.codePointAt(0);
        if (cp >= 0xd800 && cp <= 0xdfff) throw Error('Source contains invalid Unicode');
        size += cp < 128 ? 1 : cp < 2048 ? 2 : cp < 65536 ? 3 : 4;
        if (size > maximum) throw Error('Source exceeds 32 MiB');
      }
    }
    function read(file, operation) {
      if (!file || typeof file.name !== 'string' || file.name.length > 1024
          || /[\u0000-\u001f\u007f]/u.test(file.name) || !/\.(md|markdown|txt)$/i.test(file.name)) {
        throw Error('Select one .md, .markdown or .txt UTF-8 file');
      }
      if (!Number.isSafeInteger(file.size) || file.size < 0 || file.size > maximum) throw Error('Markdown file exceeds 32 MiB');
      return new Promise((resolve, reject) => {
        const reader = new FileReader(); let done = false, timer;
        const settle = (error, result) => {
          if (done) return;
          done = true; clearTimeout(timer); operation.cancelRead = null;
          reader.onload = reader.onerror = reader.onabort = null;
          if (error) { if (reader.readyState === 1) reader.abort(); reject(error); }
          else resolve(result);
        };
        operation.cancelRead = () => settle(Error('Source opening cancelled'));
        reader.onerror = () => settle(Error('Unable to read the selected Markdown file'));
        reader.onabort = () => settle(Error('Source opening cancelled'));
        reader.onload = () => {
          try {
            check(operation);
            const buffer = reader.result;
            const length = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(buffer);
            if (length !== file.size || length > maximum) throw Error('Selected file size changed during reading');
            // ignoreBOM means retain the BOM as a source character, not discard
            // it. Fatal decoding refuses corrupt UTF-8 instead of replacing it.
            const source = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(buffer);
            settle(null, source);
          } catch (error) { settle(error); }
        };
        timer = setTimeout(() => settle(Error('Reading Markdown exceeded ten seconds; select the file again')), 10000);
        try { reader.readAsArrayBuffer(file); } catch (error) { settle(error); }
      });
    }
    function install(source, selection) {
      const beforeView = editor.value, beforeAnchor = sourceAnchor;
      try {
        editor.value = source;
        const view = editor.value;
        if (view !== source.replace(/\r\n?/g, '\n')) throw Error('Editor could not accept the complete source');
        sourceAnchor = {source, view};
      } catch (error) {
        editor.value = beforeView; sourceAnchor = beforeAnchor;
        throw error;
      }
      // Publish the lossless anchor before synchronous subscribers run. This
      // invalidates in-flight image insertions through their normal input path.
      const event = new Event('input', {bubbles: true});
      const expectedRevision = revision + 1;
      ownInput = event;
      try { editor.dispatchEvent(event); } finally { ownInput = null; }
      if (revision !== expectedRevision || currentSource() !== source) previous = null;
      if (viewMode === 'read') document.getElementById('btn-toggle-view').click();
      editor.focus();
      if (selection) {
        editor.setSelectionRange(selection.start, selection.end, selection.direction);
        editor.scrollTop = selection.scrollTop;
      } else { editor.setSelectionRange(0, 0); editor.scrollTop = 0; }
      updateButtons();
    }
    open.addEventListener('click', () => attempt(() => {
      observeAccess();
      if (!editable() || pending) return;
      const operation = {revision, view: editor.value, anchor: sourceAnchor, cancelRead: null};
      pending = operation; updateButtons();
      try { picker.value = ''; picker.click(); }
      catch (error) { finish(operation); throw error; }
    }));
    picker.addEventListener('cancel', cancel);
    picker.addEventListener('change', () => {
      const operation = pending;
      if (!operation || operation.reading) return;
      const files = picker.files;
      if (!files || files.length === 0) { finish(operation); return; }
      operation.reading = true;
      const run = async () => {
        if (files.length !== 1) throw Error('Select one Markdown source file at a time');
        check(operation);
        // One reversible replacement retains at most 32 MiB on each side.
        // Validate the old source too, without allocating another UTF-8 copy.
        const beforeSource = currentSource(); boundedSource(beforeSource);
        saveStatus.textContent = 'Reading Markdown source…';
        const source = await read(files[0], operation);
        check(operation);
        if (source === beforeSource) { saveStatus.textContent = 'Selected file already matches the current source'; return; }
        const name = Array.from(files[0].name).slice(0, 160).join('');
        const accepted = window.confirm(`Replace the current Markdown source with “${name}”?\n\nDocument settings and embedded images/fonts are retained. No other files or image paths are opened. Undo source replacement is available until the next source edit; Save HTML keeps the workspace.`);
        check(operation); // Recheck even changes that did not dispatch input.
        if (!accepted) { saveStatus.textContent = modifiedNotice(); return; }
        const backup = {source: beforeSource, selection: {start: editor.selectionStart, end: editor.selectionEnd,
          direction: editor.selectionDirection, scrollTop: editor.scrollTop}};
        // No async boundary separates this final check, anchor publication and
        // input dispatch. Rendering may fail afterward; source remains saveable.
        previous = backup;
        try { install(source); } catch (error) { previous = null; throw error; }
        if (previous) { previous.view = editor.value; previous.anchor = sourceAnchor; previous.revision = revision; }
        saveStatus.textContent = 'Markdown source opened — Save HTML to keep this workspace';
      };
      run().catch(error => {
        if (pending === operation) saveStatus.textContent = 'Source not opened: ' + String(error?.message ?? error).slice(0, 2048);
      }).finally(() => finish(operation));
    });
    undo.addEventListener('click', () => attempt(() => {
      observeAccess();
      if (!previous || pending || !editable()) return;
      const backup = previous;
      previous = null; updateButtons();
      if (revision !== backup.revision || editor.value !== backup.view || sourceAnchor !== backup.anchor) {
        throw Error('Source changed after opening; undo would discard newer edits');
      }
      install(backup.source, backup.selection);
      saveStatus.textContent = modifiedNotice() || 'Previous source restored';
    }));
    editor.addEventListener('input', event => {
      revision++;
      if (event !== ownInput) { previous = null; cancel(); }
      updateButtons();
    });
    editor.addEventListener('compositionstart', () => { composing = true; revision++; previous = null; cancel(); updateButtons(); });
    editor.addEventListener('compositionend', () => { composing = false; revision++; updateButtons(); });
    window.addEventListener('pagehide', () => { suspended = true; revision++; previous = null; cancel(); updateButtons(); });
    window.addEventListener('pageshow', () => { suspended = false; composing = false; revision++; updateButtons(); });
    if (typeof MutationObserver === 'function') {
      accessObserver = new MutationObserver(accessChanged);
      accessObserver.observe(editor, {attributes: true, attributeFilter: ['readonly', 'disabled']});
      // Observe ancestors as well as the textarea: removing and reinserting
      // its pane is an ownership transition even when the same node returns.
      accessObserver.observe(document, {childList: true, subtree: true});
    }
    updateButtons();
  }

  // fmd-document-lab-v1: native, explicit authoring reports. No timer-driven
  // reparsing, browser storage, inferred source positions or report HTML.
  function installDocumentLab() {
    if (!workerExports || typeof native.analyzeDocument !== 'function') return;
    const install = () => {
      if (documentLab || !native.analysisFormats?.length) return;
      const header = document.querySelector('body > .fmd-app-header');
      const pdf = header?.querySelector('#btn-export-pdf');
      if (!pdf) return;
      const make = (tag, text, parent) => {
        const node = document.createElement(tag);
        if (text !== undefined) node.textContent = text;
        if (parent) parent.appendChild(node);
        return node;
      };
      const button = make('button', 'Document Lab');
      button.id = 'btn-document-lab'; button.type = 'button'; button.className = 'fmd-btn';
      button.setAttribute('aria-controls', 'fmd-document-lab'); button.setAttribute('aria-expanded', 'false');
      pdf.parentNode.insertBefore(button, pdf);
      const panel = make('aside', undefined, document.body);
      panel.id = 'fmd-document-lab'; panel.hidden = true;
      panel.setAttribute('role', 'region'); panel.setAttribute('aria-labelledby', 'fmd-lab-title');
      panel.style.cssText = 'position:fixed;z-index:1000;right:16px;bottom:16px;width:min(38rem,calc(100vw - 32px));max-height:75vh;overflow:auto;box-sizing:border-box;padding:20px;border:1px solid var(--border-color,#aaa);border-radius:8px;background:var(--bg-primary,#fff);color:var(--fg-primary,#222);box-shadow:0 4px 24px #0003;overflow-wrap:anywhere';
      make('h2', 'Document Lab', panel).id = 'fmd-lab-title';
      make('p', 'Analyze the current Markdown with the embedded Rust engine. Reports are read-only and never change source, settings or resources.', panel);
      make('p', 'Accessibility uses the selected Markdown dialect and engine-default PDF options.'
        + (native.analysisFormats.includes('layout') ? ' PDF layout uses this workspace’s paper, typography, running content and resources.' : ''), panel).id = 'fmd-lab-scope';
      const actions = make('div', undefined, panel);
      actions.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px';
      const action = (id, label) => {
        const node = make('button', label, actions);
        node.id = id; node.type = 'button'; node.className = 'fmd-btn'; return node;
      };
      const stats = action('btn-lab-stats', 'Analyze document');
      const audit = action('btn-lab-audit', 'Audit accessibility');
      const layout = action('btn-lab-layout', 'Verify PDF layout');
      const search = action('btn-lab-search', 'Search document');
      const save = action('btn-lab-download', 'Download report JSON');
      const cancel = action('btn-lab-cancel', 'Cancel analysis');
      const close = action('btn-lab-close', 'Close');
      const status = make('p', 'Choose an analysis. Readability scores are estimates, not language-independent measurements.', panel);
      status.id = 'fmd-lab-status'; status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite');
      const output = make('div', undefined, panel); output.id = 'fmd-lab-output';
      let pending = null, latest = null, revision = 0, navigationRevision = 0;
      const current = snapshot => snapshot && snapshot.revision === revision
        && snapshot.source === currentSource() && snapshot.settings === native.settings
        && (snapshot.kind !== 'layout' || snapshot.documentRevision === native.documentRevision)
        && !previewSuspended && !previewComposing;
      function refresh() {
        const busy = pending !== null || pendingExport !== null || settingsController?.busy || native.exportPending || native.settingsPending;
        const paused = previewSuspended || previewComposing;
        stats.hidden = !native.analysisFormats.includes('stats');
        audit.hidden = !native.analysisFormats.includes('accessibility');
        layout.hidden = !native.analysisFormats.includes('layout');
        search.hidden = !native.analysisFormats.includes('search');
        stats.disabled = audit.disabled = layout.disabled = search.disabled = busy || paused;
        save.disabled = busy || !current(latest);
        cancel.hidden = pending === null;
        panel.setAttribute('aria-busy', String(pending !== null));
      }
      function release(operation) {
        for (const [node, disabled] of operation.buttons) node.disabled = disabled;
      }
      function cancelPending(message) {
        const operation = pending;
        if (!operation) return;
        pending = null;
        native.cancelAnalysis();
        release(operation); status.textContent = message; refresh();
      }
      function invalidate(message = 'Source changed — run analysis again.') {
        revision++; navigationRevision++; latest = null;
        cancelPending(message); output.replaceChildren();
        status.textContent = message; refresh();
      }
      function showSearch(report, snapshot, content) {
        make('h3', 'Search document content', content);
        make('p', 'Search headings, prose, code, tables, definitions, math and referenced notes. Matches use literal, case-insensitive text. Buttons jump to the native preview location, not an inferred source line.', content);
        const label = make('label', 'Find text: ', content);
        const query = make('input', undefined, label);
        query.id = 'fmd-lab-search-query'; query.type = 'search'; query.maxLength = 256;
        query.setAttribute('aria-controls', 'fmd-lab-search-results');
        const find = make('button', 'Find', content); find.type = 'button'; find.className = 'fmd-btn';
        find.id = 'btn-lab-search-find';
        const summary = make('p', report.entries.length + ' content entries indexed. Enter text and choose Find.', content);
        summary.id = 'fmd-lab-search-status'; summary.setAttribute('role', 'status'); summary.setAttribute('aria-live', 'polite');
        const results = make('ol', undefined, content); results.id = 'fmd-lab-search-results';
        const headings = new Map(report.entries.filter(entry => entry.kind === 'heading')
          .map(entry => [entry.anchor, entry.text]));
        let queryRevision = 0, composing = false;
        const clear = () => {
          queryRevision++; navigationRevision++; results.replaceChildren();
          summary.textContent = 'Search text changed. Choose Find to search this index.';
        };
        function filter() {
          if (composing) return;
          if (latest !== snapshot || !current(snapshot)) {
            invalidate('Source or settings changed — search the document again.'); return;
          }
          clear();
          const wanted = query.value, capturedRevision = queryRevision;
          if (!wanted.trim()) { summary.textContent = 'Enter text to search the document.'; return; }
          if (wanted.length > 256 || Array.from(wanted).some(char => {
            const scalar = char.codePointAt(0); return scalar >= 0xd800 && scalar <= 0xdfff;
          })) {
            summary.textContent = 'Search accepts at most 256 characters of valid text.'; return;
          }
          // Escape every metacharacter: queries are literal text, never a
          // regular-expression language or a selector supplied by the document.
          const pattern = new RegExp(wanted.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'iu');
          let matches = 0;
          for (const entry of report.entries) {
            const match = pattern.exec(entry.text);
            if (!match) continue;
            matches++;
            if (matches > 200) continue;
            const row = make('li', undefined, results);
            const title = entry.kind === 'heading' ? 'H' + entry.level + ' ' + entry.text
              : entry.anchor ? 'Content in ' + (headings.get(entry.anchor) ?? 'this location') : 'Document start';
            const link = make('button', title.length > 240 ? title.slice(0, 240) + '…' : title, row);
            link.type = 'button'; link.className = 'fmd-btn';
            let start = Math.max(0, match.index - 80), end = Math.min(entry.text.length, match.index + match[0].length + 160);
            // Keep snippet boundaries on Unicode scalar boundaries. These are
            // display excerpts only; the index has no original-source spans.
            if (start && /[\uDC00-\uDFFF]/.test(entry.text[start])) start--;
            if (end < entry.text.length && /[\uDC00-\uDFFF]/.test(entry.text[end])) end++;
            const excerpt = make('p', (start ? '…' : '') + entry.text.slice(start, end) + (end < entry.text.length ? '…' : ''), row);
            excerpt.style.whiteSpace = 'pre-wrap';
            link.addEventListener('click', () => navigate({slug: entry.anchor, text: entry.text,
              ...(entry.kind === 'heading' ? {level: entry.level} : {})}, snapshot,
              () => queryRevision === capturedRevision && query.value === wanted && !composing));
          }
          summary.textContent = matches + ' matching content ' + (matches === 1 ? 'entry' : 'entries')
            + (matches > 200 ? '; showing the first 200. Refine the search to see other matches.' : '.');
        }
        find.addEventListener('click', filter);
        query.addEventListener('input', clear);
        query.addEventListener('compositionstart', () => { composing = true; clear(); });
        query.addEventListener('compositionend', () => { composing = false; clear(); });
        query.addEventListener('keydown', event => {
          if (event.key === 'Enter' && !event.isComposing && !composing) { event.preventDefault(); filter(); }
        });
      }
      function show(result, snapshot) {
        const report = result.report;
        const content = document.createDocumentFragment();
        if (result.kind === 'search') {
          showSearch(report, snapshot, content); output.replaceChildren(content); return;
        }
        const short = text => text.length > 1200 ? text.slice(0, 1200) + '…' : text;
        make('h3', result.kind === 'stats' ? 'Document intelligence'
          : result.kind === 'layout' ? 'Configured PDF layout' : 'Accessibility — engine defaults', content);
        if (result.kind === 'stats') {
          const metrics = make('dl', undefined, content);
          const values = [['Words', report.words], ['Characters (excluding whitespace)', report.characters],
            ['Source bytes', report.bytes], ['Source lines', report.lines],
            ['Reading time (seconds)', report.reading_time_secs], ['Speaking time (seconds)', report.speaking_time_secs],
            ['Flesch reading ease', report.flesch_reading_ease + ' — ' + short(report.reading_ease_label)],
            ['Flesch–Kincaid grade', report.flesch_kincaid_grade]];
          for (const [label, value] of values) { make('dt', label, metrics); make('dd', String(value), metrics); }
          make('h4', 'Structure', content);
          const inventory = make('p', undefined, content), counts = [];
          for (const [key, label] of [['headings_total', 'headings'], ['paragraphs', 'paragraphs'],
            ['code_blocks', 'code blocks'], ['tables', 'tables'], ['lists', 'lists'], ['images', 'images'], ['links_total', 'links']]) {
            const value = report.structure[key];
            if (Number.isSafeInteger(value) && value >= 0) counts.push(value + ' ' + label);
          }
          inventory.textContent = counts.join(' · ');
          make('h4', 'Outline — jump to preview', content);
          const outline = make('ol', undefined, content); outline.id = 'fmd-lab-outline';
          for (const heading of report.outline.slice(0, 200)) {
            const row = make('li', undefined, outline);
            row.style.marginLeft = (heading.level - 1) * 10 + 'px';
            const link = make('button', 'H' + heading.level + ' ' + short(heading.text), row);
            link.type = 'button'; link.className = 'fmd-btn';
            link.addEventListener('click', () => navigate(heading, snapshot));
          }
          if (!report.outline.length) make('p', 'No headings found.', content);
          if (report.outline.length > 200) make('p', 'Showing the first 200 headings; the JSON report contains all ' + report.outline.length + '.', content);
        } else if (result.kind === 'layout') {
          const metrics = make('dl', undefined, content);
          for (const [label, value] of [['Pages', report.page_count], ['Resolved internal links', report.anchors.resolved],
            ['Unresolved internal links', report.anchors.unresolved.length]]) {
            make('dt', label, metrics); make('dd', String(value), metrics);
          }
          make('p', 'Download JSON for page-by-page text positions and internal destinations.', content);
        }
        make('h4', 'Findings (' + report.findings.length + ')', content);
        const findings = make('ul', undefined, content); findings.id = 'fmd-lab-findings';
        for (const finding of report.findings.slice(0, 200)) {
          make('li', short((finding.severity ? finding.severity + ' · ' : '') + finding.code
            + ': ' + (finding.message ?? finding.detail ?? 'No further detail supplied.')), findings);
        }
        if (!report.findings.length) make('p', 'No findings returned by this check. This is not a certification of the exported document.', content);
        if (report.findings.length > 200) make('p', 'Showing the first 200 findings; download JSON for all ' + report.findings.length + '.', content);
        if (result.kind !== 'layout') make('p', 'Findings have no source spans in this native contract; no line numbers are inferred. Long display text is abbreviated; JSON retains the full report.', content);
        output.replaceChildren(content);
      }
      async function navigate(heading, snapshot, valid = () => true) {
        const navigation = ++navigationRevision;
        try {
          if (latest !== snapshot || !current(snapshot) || !valid()) throw Error('Source, settings or search changed — run analysis again before navigating.');
          status.textContent = 'Preparing the current preview…';
          const committed = await Promise.resolve(renderCurrent());
          if (committed === false || latest !== snapshot || !current(snapshot) || !valid()
              || navigation !== navigationRevision || lastRenderedSource !== snapshot.source) {
            throw Error('Preview or source changed — analyze again.');
          }
          const frame = preview.querySelector(':scope > iframe');
          if (!frame) throw Error('The native preview is unavailable. Restart preview and try again.');
          if (frame.contentDocument?.URL !== 'about:srcdoc' || frame.contentDocument?.readyState !== 'complete') {
            await new Promise((resolve, reject) => {
              const done = error => {
                clearTimeout(timer); frame.removeEventListener('load', loaded);
                if (error) reject(error); else resolve();
              };
              const loaded = () => done();
              const timer = setTimeout(() => done(Error('Preview is still loading; try the heading again.')), 10000);
              frame.addEventListener('load', loaded, {once: true});
            });
          }
          if (latest !== snapshot || !current(snapshot) || frame !== preview.querySelector(':scope > iframe')
              || !valid() || navigation !== navigationRevision || lastRenderedSource !== snapshot.source)
            throw Error('Preview changed — try the current result again.');
          // Native slugs are opaque identities, never selectors or URLs. Resolve
          // only a location inside the current sandboxed preview, not the app DOM.
          const documentStart = snapshot.kind === 'search' && heading.slug === '';
          const target = documentStart ? frame.contentDocument?.body
            : frame.contentDocument?.getElementById(heading.slug);
          if (!target || (heading.level !== undefined && target.tagName !== 'H' + heading.level))
            throw Error('This location is not available in the current preview.');
          target.setAttribute('tabindex', '-1');
          target.scrollIntoView({block: documentStart ? 'start' : 'center'});
          target.focus({preventScroll: true});
          status.textContent = (snapshot.kind === 'search' ? 'Preview location: ' : 'Preview heading: ') + heading.text.slice(0, 200);
        } catch (error) {
          if (latest === snapshot && navigation === navigationRevision) status.textContent = String(error?.message ?? error).slice(0, 2048);
          refresh();
        }
      }
      function run(kind) {
        if (pending || pendingExport || settingsController?.busy || native.exportPending || native.settingsPending) {
          status.textContent = 'Finish or cancel the current document operation first.'; return;
        }
        if (previewSuspended || previewComposing) return;
        const operation = {kind, source: currentSource(), settings: native.settings, documentRevision: native.documentRevision,
          revision: ++revision, buttons: []};
        pending = operation; latest = null; output.replaceChildren();
        for (const id of [...Object.values(publicationFormats).map(spec => spec.button), 'btn-document-settings']) {
          const node = header.querySelector('#' + id);
          if (node) { operation.buttons.push([node, node.disabled]); node.disabled = true; }
        }
        status.textContent = kind === 'stats' ? 'Analyzing document in background…'
          : kind === 'layout' ? 'Verifying the configured PDF layout…' : kind === 'search' ? 'Indexing document content in background…'
            : 'Auditing accessibility in background with engine-default PDF options…';
        refresh();
        Promise.resolve().then(() => {
          if (pending !== operation || !current(operation)) throw Object.assign(Error('Document changed'), {code: 'ANALYSIS_CANCELLED'});
          return native.analyzeDocument(kind, operation.source, () => pending === operation && current(operation));
        }).then(result => {
          if (pending !== operation || !current(operation)) throw Object.assign(Error('Document changed'), {code: 'ANALYSIS_CANCELLED'});
          if (result?.kind !== kind || result.mimeType !== 'application/json' || !(result.bytes instanceof Uint8Array)
              || !result.report || (kind === 'search'
                ? result.report.schema !== 'fmd-search-index-v1' || result.report.fullContent !== true
                  || result.report.profile !== operation.settings.profile || !Array.isArray(result.report.entries)
                : !Array.isArray(result.report.findings))) throw Error('Invalid native analysis result');
          latest = {...operation, result};
          show(result, latest);
          status.textContent = 'Analysis complete for the captured source. Download JSON to keep the report.';
        }).catch(error => {
          if (pending !== operation) return;
          status.textContent = !current(operation) || error?.code === 'ANALYSIS_CANCELLED'
            ? 'Analysis cancelled: document changed — run analysis again.'
            : 'Analysis failed: ' + String(error?.message ?? error).slice(0, 2048) + ' — source is unchanged; retry explicitly.';
        }).finally(() => {
          if (pending === operation) { pending = null; release(operation); refresh(); }
        });
      }
      button.addEventListener('click', () => {
        panel.hidden = !panel.hidden; button.setAttribute('aria-expanded', String(!panel.hidden));
        if (panel.hidden) { navigationRevision++; cancelPending('Analysis cancelled: Document Lab closed.'); }
        else { refresh(); [stats, audit, layout, search].find(action => !action.hidden)?.focus(); }
      });
      stats.addEventListener('click', () => run('stats'));
      audit.addEventListener('click', () => run('accessibility'));
      layout.addEventListener('click', () => run('layout'));
      search.addEventListener('click', () => run('search'));
      cancel.addEventListener('click', () => cancelPending('Analysis cancelled — source and resources are unchanged.'));
      close.addEventListener('click', () => {
        navigationRevision++;
        cancelPending('Analysis cancelled: Document Lab closed.');
        panel.hidden = true; button.setAttribute('aria-expanded', 'false'); button.focus();
      });
      panel.addEventListener('keydown', event => {
        if (event.key === 'Escape' && !event.isComposing) { event.preventDefault(); close.click(); }
      });
      save.addEventListener('click', () => {
        if (!current(latest)) { invalidate('Source or settings changed — analyze again before downloading.'); return; }
        attempt(() => download(latest.result.bytes, 'application/json', latest.result.kind + '.json'));
      });
      for (const event of ['fmd-native-images-changed', 'fmd-native-fonts-changed']) {
        window.addEventListener(event, () => {
          if (pending?.kind === 'layout' || latest?.kind === 'layout') invalidate('Resources changed — verify the PDF layout again.');
        });
      }
      documentLab = {invalidate, refresh, get busy() { return pending !== null; }};
      refresh();
    };
    if (native.ready) native.ready.then(ready => { if (ready === true) install(); }, () => {});
    else install();
  }

  installSettings();
  installRecoveryControls();
  installSourceFiles();
  installPublishing();
  installPublicationFormats();
  installPreviewControls();
  installExportControls();
  installDocumentLab();

  // fmd-pdf-proof-host-v1: retain the controller's exact source anchor and
  // download path rather than reconstructing source from normalized textarea.
  native?.installPdfProof?.({
    source: currentSource,
    download: blob => download(blob, 'application/pdf', 'pdf'),
    ready: () => !previewSuspended && !previewComposing,
  });

  // Invalid metadata never prevents editing or a lossless Markdown download.
  // Report it on open too, before an unchanged-source cache hit could hide it.
  updateStats();
  if (authoringProfile.error) attempt(() => { throw authoringProfile.error; });
})();
