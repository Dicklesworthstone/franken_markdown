// The ordinary demo shares Flow's bounded file transaction engine. This panel
// adapts the demo's source owner; handles never enter renderers or draft storage.
import { createFileDocumentSession } from "./flow_file_session.mjs";
import { documentName, trackSourceAccess } from "./flow_document.mjs";

const failure = (code, message) => Object.assign(new Error(message), { code });
const actions = ["open", "save", "save-as", "review", "reload", "keep", "backup", "disconnect"];
const types = [{ description: "UTF-8 Markdown", accept: { "text/plain": [".md", ".markdown", ".txt"] } }];

export function createDemoFileControls({ root, window, sourceEditor, readDocument, replaceDocument,
  renameDocument, applySource, downloadMarkdown, beforeOpen = () => {}, beforeApply = () => {},
  isBlocked = () => false, onState = () => {} }) {
  const el = Object.fromEntries([...actions, "status", "merge", "merge-content", "merge-apply", "merge-discard"]
    .map(key => [key, root.querySelector(`#direct-file-${key}`)]));
  if (Object.values(el).some(value => !value)) throw new TypeError("Direct Markdown file controls are missing.");
  if ([readDocument, replaceDocument, renameDocument, applySource, downloadMarkdown, beforeOpen, beforeApply, isBlocked, onState]
    .some(value => typeof value !== "function"))
    throw new TypeError("Direct file controls require source-owner callbacks.");
  const canOpen = window.isSecureContext === true && typeof window.showOpenFilePicker === "function";
  const canChoose = window.isSecureContext === true && typeof window.showSaveFilePicker === "function";
  let disposed = false, suspended = false, composing = false, touched = false, unloadListening = false, session;
  let shownReview;
  const listeners = [], reviewListeners = [], resolutionFields = [], reviewComposing = new Set();
  const access = trackSourceAccess([sourceEditor], () => { session?.changed(); refresh(); });
  const blocked = () => disposed || suspended || composing || access.blocked() || isBlocked();
  const unavailable = () => failure("FILE_ACCESS_CLOSED", "File access is disconnected. Return to the active editor and choose the file again.");
  function beforeUnload(event) {
    const state = session.state;
    if (!disposed && !suspended && touched && (state.dirty || state.busy || ["conflict", "uncertain"].includes(state.phase))) {
      event.preventDefault(); event.returnValue = "";
    }
  }
  function warn(enabled) {
    if (enabled === unloadListening) return;
    unloadListening = enabled;
    window[enabled ? "addEventListener" : "removeEventListener"]("beforeunload", beforeUnload);
  }
  function showReview(value) {
    if (value === shownReview) return;
    shownReview = value;
    for (const remove of reviewListeners) remove();
    reviewListeners.length = resolutionFields.length = 0;
    reviewComposing.clear();
    el["merge-content"].replaceChildren();
    el.merge.hidden = !value;
    if (!value) return;
    const make = (tag, text, parent = el["merge-content"]) => {
      const item = root.createElement(tag);
      if (text !== undefined) item.textContent = text;
      parent.appendChild(item); return item;
    };
    if (!value.conflicts.length) {
      make("p", value.action === "local" ? "The disk version is unchanged. Applying keeps your editor source."
        : value.action === "unchanged" ? "Editor and disk already agree. Applying acknowledges this disk version."
          : "Combined Markdown for review. Applying changes the editor without writing to disk.");
      const preview = make("textarea");
      preview.id = "direct-file-merge-preview"; preview.value = value.source;
      preview.readOnly = true; preview.rows = 12; preview.style.width = "100%";
      preview.setAttribute("aria-label", "Combined Markdown source");
      return;
    }
    if (value.reason !== "overlapping-edits")
      make("p", "Automatic merging could not safely finish within its limits. Choose the complete editor or disk version, or provide complete custom Markdown. The current source is retained until you apply.");
    for (const conflict of value.conflicts) {
      const row = make("fieldset"), location = conflict.endLine === null ? "whole document"
        : `base line ${conflict.startLine + 1}${conflict.endLine > conflict.startLine + 1 ? `–${conflict.endLine}` : ""}`
          + (conflict.startColumn === undefined ? "" : `, column ${conflict.startColumn + 1}`);
      make("legend", `Conflict ${conflict.index + 1}: ${location}`, row);
      for (const [key, label] of [["base", "Previous disk baseline"], ["local", "Current editor"], ["disk", "Current disk"]]) {
        const detail = make("details", undefined, row); detail.open = true;
        make("summary", label, detail);
        make("pre", conflict[key] || "(empty text)", detail);
      }
      const label = make("label", "Resolve this conflict: ", row), choice = make("select", undefined, label);
      choice.id = `direct-file-merge-choice-${conflict.index}`;
      for (const [value, text] of [["", "Choose a resolution"], ["local", "Keep editor text"],
        ["disk", "Use disk text"], ["edited", "Use custom text"]]) {
        const option = make("option", text, choice); option.value = value;
      }
      choice.value = "";
      const custom = make("textarea", undefined, row);
      custom.id = `direct-file-merge-custom-${conflict.index}`; custom.value = conflict.local;
      custom.rows = 6; custom.hidden = true; custom.style.width = "100%";
      custom.setAttribute("aria-label", `Custom Markdown for conflict ${conflict.index + 1}`);
      const changed = () => {
        // A finishing IME event or programmatic change can arrive after fields
        // are disabled. Never apply the older choices after that edit.
        if (session.state.busy === "Apply file review") session.discardReview();
        custom.hidden = choice.value !== "edited"; refresh();
      };
      const listen = (target, type, callback) => {
        target.addEventListener(type, callback);
        reviewListeners.push(() => target.removeEventListener(type, callback));
      };
      listen(choice, "change", changed);
      listen(custom, "input", changed);
      listen(custom, "compositionstart", () => { reviewComposing.add(custom); changed(); });
      listen(custom, "compositionend", () => { reviewComposing.delete(custom); changed(); });
      resolutionFields.push({ index: conflict.index, choice, custom,
        originalSource: conflict.local, displayedSource: custom.value });
    }
  }
  function refresh(state = session?.state) {
    if (disposed || suspended || !state) return;
    const busy = blocked() || !!state.busy;
    el.open.disabled = busy || !canOpen;
    el.save.disabled = busy || !state.canSave;
    el["save-as"].disabled = busy || !canChoose || !state.valid;
    el.review.disabled = busy || !state.canReview;
    el.reload.disabled = busy || !state.filename;
    el.disconnect.disabled = !state.filename && !state.busy;
    el.backup.disabled = blocked() || !state.valid;
    el.keep.disabled = blocked();
    showReview(session.review);
    for (const { choice, custom } of resolutionFields) choice.disabled = custom.disabled = busy;
    el["merge-apply"].disabled = busy || reviewComposing.size > 0 || !shownReview
      || resolutionFields.some(({ choice }) => !["local", "disk", "edited"].includes(choice.value));
    el["merge-discard"].disabled = !shownReview && !state.busy;
    const phases = {
      unlinked: "No file is connected. Source downloads and browser drafts are separate copies.",
      saved: "Current Markdown matches the last verified file save. External changes are checked when saving.",
      edited: "The current Markdown has unsaved file changes.",
      renamed: "The source filename changed. Use Save Markdown as to choose the intended file.",
      conflict: "The file changed externally. Review external changes to combine versions, keep editing, save to another file, or reload explicitly.",
      uncertain: "The save could not be verified. Keep a recovery copy, then reload explicitly or save to a different file.",
      invalid: "The source or filename exceeds the supported Markdown file limits. Your editor text is retained.",
    };
    el.status.textContent = (!canOpen && !canChoose ? "Direct file pickers are unavailable here. Open Markdown and Download Markdown still work. " : "")
      + (state.filename ? `Connected file: ${state.filename}. ` : "") + (phases[state.phase] ?? "") + ` ${state.message}`;
    warn(touched && (state.dirty || !!state.busy || ["conflict", "uncertain"].includes(state.phase)));
    onState(state);
  }
  function hostTransaction(owner, action) {
    const revision = access.synchronize();
    if (owner !== session || blocked()) throw unavailable();
    const result = action();
    // Input/focus callbacks may lock, detach, suspend or replace this owner.
    // Their newer state is retained; it cannot acquire an older file handle.
    if (owner !== session || access.synchronize() !== revision || blocked())
      throw failure("STALE_SOURCE", "Editor access changed during file installation; no file was connected.");
    return result;
  }
  function start() {
    const owner = createFileDocumentSession({
      readDocument,
      replaceDocument: next => hostTransaction(owner, () => replaceDocument(next)),
      renameDocument: name => hostTransaction(owner, () => renameDocument(name)),
      applySource: (next, expected) => hostTransaction(owner, () => applySource(next, expected)),
      isBlocked: () => { access.synchronize(); return owner !== session || blocked(); },
      onState: state => { if (session === owner) refresh(state); },
    });
    session = owner;
    refresh();
  }
  function execute(action, replacing = false) {
    try {
      access.synchronize();
      if (disposed || suspended) throw unavailable();
      if (blocked() || session.state.busy) throw failure("FILE_BUSY", "Finish the current file operation, source import or text composition first.");
      const owner = session;
      if (replacing) beforeOpen();
      if (owner !== session || blocked()) throw unavailable();
      touched = true;
      // Keep pickers in the original click/key task, before any promise hop.
      return Promise.resolve(action(owner));
    } catch (error) { return Promise.reject(error); }
  }
  const confirmOpen = ({ filename }) => window.confirm(
    `Replace the editor with ${filename}? Download Markdown first to keep the current source. Raw HTML will be turned off and local image access revoked.`,
  );
  const open = () => execute(owner => owner.open(canOpen ? () => window.showOpenFilePicker({ multiple: false,
    excludeAcceptAllOption: true, types }) : undefined, confirmOpen), true);
  const reload = () => execute(owner => owner.reload(confirmOpen), true);
  const reviewChanges = () => execute(owner => owner.reviewChanges());
  function applyReviewedChanges() {
    return execute(owner => {
      if (reviewComposing.size)
        throw failure("FILE_BUSY", "Finish composing the custom resolution before applying.");
      const review = shownReview;
      const choices = resolutionFields.map(({ index, choice, custom, originalSource, displayedSource }) => ({ index,
        choice: choice.value, ...(choice.value === "edited"
          ? { source: custom.value === displayedSource ? originalSource : custom.value } : {}) }));
      beforeApply(); // Retire older source-recovery intent before reading disk.
      if (owner !== session || blocked()) throw unavailable();
      return owner.applyReview(review, choices);
    });
  }
  function backup() {
    if (blocked()) throw unavailable();
    if (downloadMarkdown() !== true) throw failure("SOURCE_DOWNLOAD_FAILED", "Markdown download could not start. The source remains in the editor.");
    el.status.textContent = "Recovery Markdown download requested. Check your downloads. This did not overwrite the connected file or mark it saved.";
    return Object.freeze({ downloaded: true });
  }
  function saveAs() {
    if (!canChoose) {
      try { return Promise.resolve(backup()); } catch (error) { return Promise.reject(error); }
    }
    return execute(owner => owner.saveAs(name => window.showSaveFilePicker({
      suggestedName: documentName(/\.(md|markdown|txt)$/i.test(name) ? name : `${name}.md`),
      excludeAcceptAllOption: true, types,
    }), ({ filename }) => window.confirm(`Overwrite the existing contents of ${filename} with this Markdown source? This changes the selected file on disk.`)));
  }
  const save = () => session.state.filename && session.state.phase !== "renamed"
    ? execute(owner => owner.save()) : saveAs();
  function changed() { if (!disposed && !suspended) { touched = true; session.changed(); } }
  function replaced() { if (!disposed && !suspended) { touched = true; session.detach(); } }
  function report(error, owner) {
    if (disposed || suspended || session !== owner) return;
    refresh();
    el.status.textContent += ` ${error?.code ?? "FILE_OPERATION_FAILED"}: ${error?.message ?? "File access failed; download Markdown to keep a separate copy."}`;
  }
  function invoke(action, event) {
    if (disposed || suspended || event?.defaultPrevented || event?.currentTarget?.disabled) return;
    const owner = session;
    try { Promise.resolve(action()).catch(error => report(error, owner)); }
    catch (error) { report(error, owner); }
  }
  const listen = (target, type, callback) => { target.addEventListener(type, callback); listeners.push(() => target.removeEventListener(type, callback)); };
  for (const [id, action] of Object.entries({ open, save, "save-as": saveAs, reload, review: reviewChanges,
    "merge-apply": applyReviewedChanges, "merge-discard": () => session.discardReview(),
    keep: () => sourceEditor.focus(), backup, disconnect: () => session.detach() }))
    listen(el[id], "click", event => invoke(action, event));
  listen(sourceEditor, "input", changed);
  listen(sourceEditor, "compositionstart", () => { composing = true; changed(); refresh(); });
  listen(sourceEditor, "compositionend", () => { composing = false; changed(); refresh(); });
  listen(window, "focus", () => refresh());
  listen(window, "keydown", event => {
    if (disposed || suspended || event.defaultPrevented || event.altKey || !(event.ctrlKey || event.metaKey)
      || event.key?.toLowerCase() !== "s" || event.isComposing || event.keyCode === 229 || composing) return;
    event.preventDefault();
    if (!event.repeat) invoke(event.shiftKey ? saveAs : save);
  });
  function pause() {
    suspended = true;
    composing = false;
    session.dispose();
    showReview(null);
    warn(false);
    for (const id of actions) el[id].disabled = true;
    el["merge-apply"].disabled = el["merge-discard"].disabled = true;
    el.status.textContent = "Direct file access disconnected. Source is retained; choose the file again after returning to this page.";
    onState(null);
  }
  start();
  return Object.freeze({
    open, save, saveAs, reload, reviewChanges, applyReviewedChanges, backup, changed, replaced, refresh,
    disconnect() { if (!disposed && !suspended) session.detach(); },
    get state() { return session.state; },
    suspend() { if (!disposed && !suspended) pause(); },
    resume() { if (!disposed && suspended) { suspended = false; start(); } },
    dispose() {
      if (disposed) return;
      pause(); disposed = true;
      access.dispose();
      for (const remove of listeners) remove();
    },
  });
}
