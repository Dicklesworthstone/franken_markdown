// Separate entrypoint from the preview: source recovery remains available even
// when its WASM artifact, worker startup or Canvas renderer cannot load.
import { createSourceControls, createSourceEditingControls } from "./flow_document.mjs";
import { createDraftControls } from "./flow_draft_controls.mjs";
import { createFileControls } from "./flow_file_controls.mjs";
import { createSourceFormattingControls } from "./source_formatting.mjs";
import { createRenderSettingsControls, getRenderSettingsBinding } from "./flow_render_settings.mjs";
import { createFlowProjectControls } from "./flow_project_controls.mjs";
import { getFlowImageState } from "./flow_image_state.mjs";

const source = document.querySelector("#source"),
  filename = document.querySelector("#source-filename");
const status = document.querySelector("#source-status");
const renderSettings = getRenderSettingsBinding(source);
const imageState = getFlowImageState(source),
  embeddedImages = document.querySelector("#embedded-images"),
  clearImages = document.querySelector("#clear-images"),
  selectedImages = document.querySelector("#images");
let suspended = false;
let controls = null,
  drafts = null,
  editing = null,
  formatting = null,
  files = null,
  projects = null,
  settings = null,
  releaseSettings = null,
  replacingSettings = null,
  replacingImages = null,
  retained = null;
function showImageState({ sources, embedded }) {
  if (embeddedImages) { embeddedImages.checked = embedded; embeddedImages.disabled = suspended; }
  if (clearImages) clearImages.disabled = suspended || (!sources.count && !embedded);
  const insert = document.querySelector("#insert-images"), status = document.querySelector("#image-status");
  if (insert) insert.disabled = suspended || sources.count === 0;
  if (status) status.textContent = suspended
    ? "Image access revoked while the page is suspended. Select files or enable embedded images again after returning."
    : `${sources.count} selected images authorized${sources.rootName ? ` from ${sources.rootName}; Markdown path: ${sources.documentPath || "folder root"}` : ""}. Embedded images are ${embedded ? "enabled" : "disabled"}. Network image loading is disabled.`;
}
const releaseImages = imageState.subscribe(showImageState);
embeddedImages?.addEventListener("change", () => {
  if (suspended) { embeddedImages.checked = false; return; }
  imageState.replace(imageState.current.sources, { embedded: embeddedImages.checked });
});
clearImages?.addEventListener("click", () => {
  if (selectedImages) selectedImages.value = "";
  imageState.revoke();
});
showImageState(imageState.current);
function start() {
  projects?.dispose();
  projects = null;
  releaseSettings?.();
  releaseSettings = null;
  settings?.dispose();
  files?.dispose();
  files = null;
  controls?.dispose();
  drafts?.dispose();
  formatting?.dispose();
  editing?.dispose();
  const initial =
    retained && retained.view === source.value && retained.document.filename === filename.value
      ? retained.document
      : undefined;
  retained = null;
  // Authoring settings load with source recovery, even when the generated WASM
  // or Canvas entrypoint cannot be imported. Renderer restarts are subscribers.
  settings = createRenderSettingsControls({
    root: document, sourceEditor: source,
    initial: renderSettings.settings.values,
    resetOnDocumentReplacement: false,
    onInvalidate: () => renderSettings.invalidate(),
    onApply: next => renderSettings.publish(next),
  });
  releaseSettings = renderSettings.attach(settings);
  controls = createSourceControls({
    sourceEditor: source,
    filename,
    open: document.querySelector("#open-markdown"),
    prepare: document.querySelector("#prepare-markdown"),
    download: document.querySelector("#source-download"),
    status,
    initialDocument: initial,
    confirmReplace: (next) =>
      window.confirm(
        `Replace the current editor with ${next.filename}? Download the current Markdown first to keep a separate copy.`,
      ),
    // Source/settings/image ownership changes synchronously, even without WASM.
    // Ordinary imports clear selected files; portable replacement installs only
    // its already-admitted resource review before any input notification.
    onReplace() {
      settings.restore(replacingSettings ?? { ...settings.settings.preview, profile: null, smartPunctuation: false });
      const previous = imageState.current;
      if (replacingImages)
        imageState.replace(replacingImages.sources, { embedded: replacingImages.embedded });
      else imageState.clearSelected();
      if (selectedImages) selectedImages.value = "";
      const event = new Event("fmd-document-replaced");
      Object.defineProperties(event, {
        imageOwnership: { value: imageState.current },
        imageOwnershipChanged: { value: previous !== imageState.current },
      });
      source.dispatchEvent(event);
    },
  });
  projects = createFlowProjectControls({
    root: document, sourceControls: controls, settingsControls: settings, renderSettings, imageState,
    replaceProject(project, images) {
      replacingSettings = project.settings;
      replacingImages = images ?? null;
      try { controls.replace(project.document); }
      finally { replacingSettings = null; replacingImages = null; }
    },
    confirmReplace: project => window.confirm(
      `Replace the current editor and publishing settings with ${project.document.filename}? Download a project first to keep the current work. `
      + (project.resources
        ? `Restore ${project.resources.imageCount} included images (${project.resources.imageBytes} bytes), including unused selections. Embedded images will be ${project.resources.embeddedImages ? "enabled" : "disabled"}. Current image access will be replaced.`
        : "Current image access will be revoked."),
    ),
  });
  editing = createSourceEditingControls({
    sourceEditor: source,
    undo: document.querySelector("#source-undo"),
    redo: document.querySelector("#source-redo"),
    query: document.querySelector("#source-find"),
    ignoreCase: document.querySelector("#source-find-insensitive"),
    previous: document.querySelector("#source-find-previous"),
    next: document.querySelector("#source-find-next"),
    replacement: document.querySelector("#source-replacement"),
    replace: document.querySelector("#source-replace"),
    replaceAll: document.querySelector("#source-replace-all"),
    status: document.querySelector("#source-edit-status"),
  });
  formatting = createSourceFormattingControls({
    sourceEditor: source,
    status: document.querySelector("#source-edit-status"),
  });
  try {
    files = createFileControls({
      root: document,
      window,
      controls,
      sourceEditor: source,
      filename,
    });
  } catch {
    status.textContent =
      "Direct file saving is unavailable. Source import and Markdown downloads remain available.";
  }
  drafts = createDraftControls({
    sourceEditor: source,
    filename,
    remember: document.querySelector("#remember-draft"),
    refresh: document.querySelector("#refresh-draft"),
    restore: document.querySelector("#restore-draft"),
    forget: document.querySelector("#forget-draft"),
    save: document.querySelector("#save-draft"),
    status: document.querySelector("#draft-status"),
    readDocument: () => controls.snapshot(),
    restoreDocument: (next) => controls.replace(next),
    confirmRestore: (next) =>
      window.confirm(
        `Restore ${next.filename} from browser draft storage and replace the current editor? Current image access will be revoked.`,
      ),
    confirmForget: (name) =>
      window.confirm(
        `Forget the stored draft ${name ?? ""}? This removes only its stored source, not the current editor. Download Markdown first for a separate copy.`,
      ),
  });
}
window.addEventListener("pagehide", (event) => {
  suspended = true;
  imageState.revoke();
  showImageState(imageState.current);
  if (selectedImages) selectedImages.value = "";
  if (!event.persisted) releaseImages();
  // Preserve only the in-memory source for bfcache, never handles/image grants.
  // Do not claim an asynchronous unload save completed. Only a prior IndexedDB
  // transaction acknowledgment is durable enough to report as saved.
  if (event.persisted) {
    try {
      retained = { document: controls.snapshot(), view: source.value };
    } catch {
      retained = null;
    }
  }
  projects?.dispose();
  projects = null;
  releaseSettings?.();
  releaseSettings = null;
  settings?.dispose();
  settings = null;
  files?.dispose();
  files = null;
  controls?.dispose();
  drafts?.dispose();
  formatting?.dispose();
  editing?.dispose();
  controls = null;
  drafts = null;
  editing = null;
  formatting = null;
});
window.addEventListener("pageshow", (event) => {
  if (event.persisted) {
    suspended = false;
    showImageState(imageState.current);
    start();
  }
});
start();
