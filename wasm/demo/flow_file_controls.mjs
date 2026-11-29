import { FlowError } from "../flow_session.mjs";
import { documentName, trackSourceAccess } from "./flow_document.mjs";
import { createFileDocumentSession } from "./flow_file_session.mjs";

const buttons = Object.freeze({
  "file-open": "Open editable Markdown",
  "file-save": "Save current file",
  "file-save-as": "Save Markdown as…",
  "file-review": "Review external changes",
  "file-reload": "Reload file version",
  "file-keep": "Keep editing",
  "file-backup": "Prepare recovery download",
  "file-disconnect": "Disconnect file",
});
function mount(root) {
  let panel = root.querySelector("#file-controls");
  if (!panel) {
    panel = root.createElement("fieldset");
    panel.id = "file-controls";
    const legend = root.createElement("legend");
    legend.textContent = "Direct Markdown file saving";
    const help = root.createElement("p");
    help.id = "file-help";
    help.textContent =
      "These optional controls can overwrite a file you explicitly choose. No automatic disk saves occur. Open/reload replaces source after confirmation; saving preserves edits and image access. Handles are never stored and are disconnected when this page is suspended.";
    panel.append(legend, help);
    const actions = root.createElement("p");
    for (const [id, label] of Object.entries(buttons)) {
      const button = root.createElement("button");
      button.id = id;
      button.type = "button";
      button.textContent = label;
      button.disabled = true;
      button.setAttribute("aria-describedby", "file-help file-status");
      button.style.minHeight = "44px";
      button.style.margin = "4px";
      actions.append(button);
    }
    const status = root.createElement("p");
    status.id = "file-status";
    status.setAttribute("role", "status");
    status.style.overflowWrap = "anywhere";
    const caution = root.createElement("p");
    caution.textContent =
      "A saved baseline is not continuous disk monitoring. Save checks exact contents before overwrite and verifies them afterward, but another application can still race the final close. Review external changes to combine editor and disk versions without writing a file. You can also keep editing, save to a different file, or prepare a download before reloading.";
    const guide = root.createElement("a");
    guide.href = "../FILES.md";
    guide.textContent = "File saving details and browser limits";
    const review = root.createElement("fieldset");
    review.id = "file-merge";
    review.hidden = true;
    const reviewLegend = root.createElement("legend");
    reviewLegend.textContent = "Review changes from the connected file";
    const reviewHelp = root.createElement("p");
    reviewHelp.id = "file-merge-help";
    reviewHelp.textContent = "Independent changes are combined automatically. Choose an explicit resolution for each conflict. Apply changes only the editor and preserves undo history, rendering settings, and image access. Use Save current file afterward to write the result.";
    const content = root.createElement("div");
    content.id = "file-merge-content";
    review.append(reviewLegend, reviewHelp, content);
    for (const [id, label] of [["file-merge-apply", "Apply review to editor"],
      ["file-merge-discard", "Discard review"]]) {
      const button = root.createElement("button");
      button.id = id; button.type = "button"; button.textContent = label;
      button.setAttribute("aria-describedby", "file-merge-help file-status");
      button.style.minHeight = "44px"; button.style.margin = "4px";
      review.append(button);
    }
    panel.append(actions, status, review, caution, guide);
    const anchor = root.querySelector("#source-status");
    if (!anchor?.parentNode) throw new Error("Source status mount is missing.");
    anchor.parentNode.insertBefore(panel, anchor.nextSibling);
  }
  const elements = Object.fromEntries(
    [...Object.keys(buttons), "file-status", "file-merge", "file-merge-content",
      "file-merge-apply", "file-merge-discard"].map((id) => [id, root.querySelector(`#${id}`)]),
  );
  if (Object.values(elements).some((value) => !value))
    throw new Error("File controls markup is incomplete.");
  return { panel, elements };
}

/** Independent of renderer and storage. Callbacks into the existing source
 * controller preserve its original bytes, replacement events and downloads.
 * Native file/permission dialogs must remain in the direct click/key task.
 */
export function createFileControls({
  root,
  window,
  controls,
  sourceEditor,
  filename,
  confirm = (text) => window.confirm(text),
}) {
  const { elements: el } = mount(root),
    listeners = [];
  const canOpen =
    window.isSecureContext === true && typeof window.showOpenFilePicker === "function";
  const canChoose =
    window.isSecureContext === true && typeof window.showSaveFilePicker === "function";
  const ordinaryOpen = root.querySelector("#open-markdown");
  const composing = new Set();
  let disposed = false,
    touched = false,
    unloadListening = false,
    session;
  let shownReview = null;
  const resolutionFields = [], reviewListeners = [], reviewComposing = new Set();
  // A pending picker, permission or staged write belongs to the editor access
  // that admitted it. Lock/unlock and detach/reattach must retire that operation,
  // even when no input event occurs and both fields look unchanged afterward.
  const access = trackSourceAccess([sourceEditor, filename], () => session?.changed());
  const blocked = () => composing.size > 0 || access.blocked();
  const types = [
    { description: "UTF-8 Markdown", accept: { "text/plain": [".md", ".markdown", ".txt"] } },
  ];
  const beforeUnload = (event) => {
    const state = session.state;
    if (touched && (state.dirty || state.busy || ["conflict", "uncertain"].includes(state.phase))) {
      event.preventDefault();
      event.returnValue = "";
    }
  };
  function showReview(value) {
    if (value === shownReview) return;
    shownReview = value;
    for (const remove of reviewListeners) remove();
    reviewListeners.length = 0;
    resolutionFields.length = 0;
    reviewComposing.clear();
    const content = el["file-merge-content"];
    content.textContent = "";
    el["file-merge"].hidden = !value;
    if (!value) return;
    const make = (tag, text, parent = content) => {
      const node = root.createElement(tag);
      if (text !== undefined) node.textContent = text;
      parent.append(node); return node;
    };
    if (!value.conflicts.length) {
      make("p", value.action === "local"
        ? "The disk version is unchanged. Applying keeps your current editor source."
        : value.action === "unchanged"
          ? "Editor and disk already agree. Applying acknowledges this reviewed disk version."
          : "Combined source for review. Applying does not write to disk.");
      const preview = make("textarea");
      preview.id = "file-merge-preview"; preview.value = value.source;
      preview.readOnly = true; preview.rows = 12;
      preview.setAttribute("aria-label", "Combined Markdown source");
      preview.style.width = "100%";
      return;
    }
    if (value.reason !== "overlapping-edits")
      make("p", "Automatic merging could not safely finish within its limits. Choose the complete editor or disk version, or provide complete custom Markdown. Nothing is discarded until you apply.");
    for (const conflict of value.conflicts) {
      const row = make("fieldset");
      const location = conflict.endLine === null ? "whole document"
        : `base line ${conflict.startLine + 1}${conflict.endLine > conflict.startLine + 1 ? `–${conflict.endLine}` : ""}`
          + (conflict.startColumn === undefined ? "" : `, column ${conflict.startColumn + 1}`);
      make("legend", `Conflict ${conflict.index + 1}: ${location}`, row);
      for (const [key, label] of [["base", "Previous disk baseline"], ["local", "Current editor"], ["disk", "Current disk"]]) {
        const detail = make("details", undefined, row);
        detail.open = true;
        make("summary", label, detail);
        const text = make("pre", conflict[key] || "(empty text)", detail);
        text.style.whiteSpace = "pre-wrap"; text.style.overflowWrap = "anywhere";
        text.style.maxHeight = "12rem"; text.style.overflow = "auto";
      }
      const label = make("label", "Resolve this conflict: ", row);
      const choice = make("select", undefined, label);
      choice.id = `file-merge-choice-${conflict.index}`;
      for (const [value, text] of [["", "Choose a resolution"], ["local", "Keep editor text"],
        ["disk", "Use disk text"], ["edited", "Use custom text"]]) {
        const option = make("option", text, choice); option.value = value;
      }
      choice.value = "";
      const custom = make("textarea", undefined, row);
      custom.id = `file-merge-custom-${conflict.index}`;
      custom.value = conflict.local; custom.rows = 6; custom.hidden = true;
      custom.setAttribute("aria-label", `Custom Markdown for conflict ${conflict.index + 1}`);
      custom.style.width = "100%";
      const changed = () => {
        // Disabled fields can still emit programmatic or finishing IME input.
        // Never apply older choices after the visible review has changed.
        if (session.state.busy === "Apply file review") session.discardReview();
        custom.hidden = choice.value !== "edited"; refresh();
      };
      const listen = (node, type, callback) => {
        node.addEventListener(type, callback);
        reviewListeners.push(() => node.removeEventListener(type, callback));
      };
      listen(choice, "change", changed);
      listen(custom, "input", changed);
      listen(custom, "compositionstart", () => { reviewComposing.add(custom); changed(); });
      listen(custom, "compositionend", () => { reviewComposing.delete(custom); changed(); });
      resolutionFields.push({ index: conflict.index, choice, custom });
    }
  }
  function refresh(state = session.state) {
    if (disposed) return;
    const busy = !!state.busy || blocked();
    el["file-open"].disabled = busy || !canOpen;
    el["file-save"].disabled = busy || !state.canSave;
    el["file-save-as"].disabled = busy || !canChoose || !state.valid;
    el["file-reload"].disabled = busy || !state.filename;
    el["file-review"].disabled = busy || !state.canReview;
    el["file-disconnect"].disabled = !state.filename && !state.busy;
    el["file-backup"].disabled = composing.size > 0 || !state.valid;
    el["file-keep"].disabled = composing.size > 0;
    showReview(session?.review ?? null);
    el["file-merge-apply"].disabled = busy || reviewComposing.size > 0 || !shownReview
      || resolutionFields.some(({ choice }) => !["local", "disk", "edited"].includes(choice.value));
    el["file-merge-discard"].disabled = !shownReview && !state.busy;
    for (const { choice, custom } of resolutionFields) choice.disabled = custom.disabled = busy;
    const phases = {
      unlinked: "No connected file; source has not been saved through these controls.",
      saved:
        "Current source matches the last verified disk baseline. External changes are checked when saving, not monitored continuously.",
      edited: "Edited: current source differs from the last verified disk baseline.",
      renamed: "Source filename changed. Use Save Markdown as to choose the intended target.",
      conflict:
        "Disk conflict: current-file saving is paused. Review external changes, keep editing, save to a different file, or reload explicitly.",
      uncertain:
        "Save outcome uncertain: do not assume this file was saved. Keep a separate copy before reloading.",
      invalid: "Repair the source or filename before saving. Invalid input has not been discarded.",
    };
    const availability =
      !canOpen && !canChoose
        ? "Direct file pickers are unavailable here. The ordinary file input and Prepare Markdown download still work. "
        : "";
    el["file-status"].textContent =
      `${availability}${state.filename ? `Connected file: ${state.filename}. ` : ""}${phases[state.phase] ?? ""} ${state.message}`;
    const warn =
      touched && (state.dirty || !!state.busy || ["conflict", "uncertain"].includes(state.phase));
    if (warn && !unloadListening) {
      window.addEventListener("beforeunload", beforeUnload);
      unloadListening = true;
    } else if (!warn && unloadListening) {
      window.removeEventListener("beforeunload", beforeUnload);
      unloadListening = false;
    }
  }
  session = createFileDocumentSession({
    readDocument: () => controls.snapshot(),
    replaceDocument: (next) => controls.replace(next),
    applySource: typeof controls.applySource === "function"
      ? (next, expected) => controls.applySource(next, expected) : undefined,
    renameDocument: (name) => {
      filename.value = name;
      filename.dispatchEvent(new Event("input", { bubbles: true }));
    },
    isBlocked: () => {
      // Drain deferred DOM records at every asynchronous transaction fence.
      access.synchronize();
      return blocked() || !!ordinaryOpen?.disabled;
    },
    onState: refresh,
  });
  const confirmation = ({ filename: name }) =>
    confirm(
      `Replace the editor with ${name}? Current unsaved edits and undo history will be replaced, and image access revoked. Prepare a recovery download first to keep a separate copy.`,
    );
  function open() {
    // Consume access changes from before this explicit action, before the file
    // session captures its owner. Its fences still catch changes during access.
    access.synchronize();
    return session.open(
      canOpen
        ? () => window.showOpenFilePicker({ multiple: false, excludeAcceptAllOption: true, types })
        : undefined,
      confirmation,
    );
  }
  function saveAs() {
    access.synchronize();
    return session.saveAs(
      canChoose
        ? (name) => {
            const suggestedName = documentName(
              /\.(md|markdown|txt)$/i.test(name) ? name : `${name}.md`,
            );
            return window.showSaveFilePicker({
              suggestedName,
              excludeAcceptAllOption: true,
              types,
            });
          }
        : undefined,
      ({ filename: name }) =>
        confirm(
          `Overwrite the existing contents of ${name} with this Markdown source? This changes the selected file on disk.`,
        ),
    );
  }
  function backup() {
    if (disposed) throw new FlowError("SESSION_DISPOSED", "File controls are disposed.");
    controls.prepareDownload();
    root.querySelector("#source-download")?.focus();
    el["file-status"].textContent =
      "Recovery Markdown prepared. Click the source Download link to save it. This has not overwritten a file or marked the current file saved.";
  }
  function save() {
    access.synchronize();
    const state = session.state;
    if (state.filename && state.phase !== "renamed") return session.save();
    return canChoose ? saveAs() : backup();
  }
  function reload() {
    access.synchronize();
    return session.reload(confirmation);
  }
  function reviewChanges() {
    access.synchronize();
    return session.reviewChanges();
  }
  function applyReviewedChanges() {
    if (reviewComposing.size)
      throw new FlowError("FILE_BUSY", "Finish composing the custom resolution before applying.");
    access.synchronize();
    const value = shownReview;
    const choices = resolutionFields.map(({ index, choice, custom }) => ({ index,
      choice: choice.value, ...(choice.value === "edited" ? { source: custom.value } : {}) }));
    return session.applyReview(value, choices);
  }
  function report(error) {
    if (disposed) return;
    refresh();
    el["file-status"].textContent +=
      ` ${error instanceof FlowError ? `${error.code}: ${error.message}` : "File controls failed; prepare a source download to keep your work."}`;
  }
  const listen = (element, type, handler) => {
    element.addEventListener(type, handler);
    listeners.push(() => element.removeEventListener(type, handler));
  };
  // Invoke action before wrapping its result: deferring it to a microtask would
  // needlessly risk the user activation required by native permission prompts.
  const run = (action) => (event) => {
    if (disposed || event?.defaultPrevented || event?.currentTarget?.disabled) return;
    try {
      Promise.resolve(action()).catch(report);
    } catch (error) {
      report(error);
    }
  };
  const changed = () => {
    touched = true;
    session.changed();
  };
  listen(sourceEditor, "input", changed);
  listen(filename, "input", changed);
  listen(sourceEditor, "fmd-document-replaced", () => session.detach());
  for (const field of [sourceEditor, filename]) {
    listen(field, "compositionstart", () => {
      composing.add(field);
      changed();
    });
    listen(field, "compositionend", () => {
      composing.delete(field);
      changed();
    });
  }
  if (ordinaryOpen) listen(ordinaryOpen, "change", () => session.changed());
  listen(el["file-open"], "click", run(open));
  listen(el["file-save"], "click", run(save));
  listen(el["file-save-as"], "click", run(saveAs));
  listen(el["file-review"], "click", run(reviewChanges));
  listen(el["file-merge-apply"], "click", run(applyReviewedChanges));
  listen(el["file-merge-discard"], "click", run(() => session.discardReview()));
  listen(
    el["file-reload"],
    "click",
    run(reload),
  );
  listen(
    el["file-disconnect"],
    "click",
    run(() => session.detach()),
  );
  listen(el["file-backup"], "click", run(backup));
  listen(
    el["file-keep"],
    "click",
    run(() => sourceEditor.focus()),
  );
  listen(window, "keydown", (event) => {
    if (
      disposed ||
      event.defaultPrevented ||
      event.altKey ||
      !(event.ctrlKey || event.metaKey) ||
      event.key?.toLowerCase() !== "s" ||
      event.isComposing ||
      event.keyCode === 229 ||
      composing.size > 0
    )
      return;
    event.preventDefault();
    if (event.repeat) return;
    run(event.shiftKey ? () => (canChoose ? saveAs() : backup()) : save)();
  });
  listen(window, "focus", () => refresh());
  refresh();
  return Object.freeze({
    open,
    save,
    saveAs,
    reload,
    reviewChanges,
    applyReviewedChanges,
    backup,
    disconnect: () => session.detach(),
    get state() {
      return session.state;
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      access.dispose();
      composing.clear();
      session.dispose();
      showReview(null);
      for (const remove of listeners) remove();
      listeners.length = 0;
      if (unloadListening) window.removeEventListener("beforeunload", beforeUnload);
      unloadListening = false;
      for (const id of Object.keys(buttons)) el[id].disabled = true;
      el["file-merge-apply"].disabled = el["file-merge-discard"].disabled = true;
      el["file-status"].textContent =
        "File access disconnected. Source is retained; reopen explicitly after returning to the page.";
    },
  });
}
