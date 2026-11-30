import { createCanvasNavigationControls } from "./flow_canvas_navigation.mjs";
import { FlowImageAssets, loadEmbeddedFlowImage } from "../flow-assets.js";
import { FlowCanvasRenderer } from "../flow-canvas.js";
import { readFlowDocument } from "../flow-reader.js";
import { createWorkerFlowSession } from "../flow-worker.js";
import { createPdfVerificationControls } from "./flow_pdf_verification_controls.mjs";
import { createExportControls } from "./flow_export_controls.mjs";
import { createPreviewController } from "./flow_preview_controller.mjs";
import { createReadingControls } from "./flow_reading_controls.mjs";
import { getRenderSettingsBinding, pdfLayoutVerificationOptions } from "./flow_render_settings.mjs";
import { createDirectoryImageControls, createLocalImageSources } from "./local_image_sources.mjs";
import { getFlowImageState } from "./flow_image_state.mjs";

const source = document.querySelector("#source"),
  viewport = document.querySelector("#viewport");
const canvas = document.querySelector("#preview"),
  extent = document.querySelector("#extent");
const status = document.querySelector("#status"),
  reading = document.querySelector("#reading");
const link = document.querySelector("#hit"),
  restart = document.querySelector("#restart");
const files = document.querySelector("#images"),
  imageStatus = document.querySelector("#image-status");
const embeddedImages = document.querySelector("#embedded-images");
const insertImages = document.querySelector("#insert-images"),
  clearImages = document.querySelector("#clear-images");
const imageState = getFlowImageState(source);
embeddedImages.checked = imageState.current.embedded;
let controller = null,
  painter = null,
  scheduled = 0,
  localSources = imageState.current.sources,
  readingControls = null,
  exportControls = null,
  verificationControls = null;

const renderSettings = getRenderSettingsBinding(source);
let suspended = false;

// One owner across worker restarts and persisted page suspension keeps hit RPCs
// bounded and prevents stale results from acquiring a replacement document.
const canvasNavigation = createCanvasNavigationControls({
  canvas, viewport, sourceEditor: source,
  sourceButton: document.querySelector("#canvas-source"),
  followButton: document.querySelector("#canvas-follow"),
  status: link,
  externalLink: {
    panel: document.querySelector("#canvas-external"),
    destination: document.querySelector("#canvas-external-target"),
    button: document.querySelector("#canvas-external-open"),
    openWindow: (...args) => window.open(...args),
  },
  getOwner: () => ({ controller, painter }),
  onNavigate(location) {
    viewport.scrollTop = Math.max(0, location.bounds.y - 16);
    update();
  },
});

function start() {
  if (suspended) return;
  readingControls?.dispose();
  exportControls?.dispose();
  verificationControls?.dispose();
  exportControls = createExportControls({
    html: document.querySelector("#export-html"),
    pdf: document.querySelector("#export-pdf"),
    epub: document.querySelector("#export-epub"),
    svg: document.querySelector("#export-svg"),
    download: document.querySelector("#export-download"),
    status: document.querySelector("#export-status"),
    sourceEditor: source,
    exportDocument: (format, options, currentSource) =>
      controller.exportDocument(format, options, currentSource),
    readOptions: (format) => renderSettings.exportOptions(format),
  });
  verificationControls = createPdfVerificationControls({
    verify: document.querySelector("#verify-pdf"),
    cancel: document.querySelector("#verify-cancel"),
    download: document.querySelector("#verify-download"),
    status: document.querySelector("#verify-status"),
    findings: document.querySelector("#verify-findings"),
    sourceEditor: source,
    verifyPdf: (options, currentSource, control) =>
      controller.verifyPdf(options, currentSource, control),
    readOptions: () => pdfLayoutVerificationOptions(renderSettings.exportOptions("pdf")),
  });
  readingControls = createReadingControls({
    root: reading,
    panel: document.querySelector("#reader-panel"),
    query: document.querySelector("#find-text"),
    insensitive: document.querySelector("#find-insensitive"),
    wholeWord: document.querySelector("#find-whole-word"),
    previous: document.querySelector("#find-previous"),
    next: document.querySelector("#find-next"),
    outline: document.querySelector("#outline"),
    sourceButton: document.querySelector("#reading-source"),
    status: document.querySelector("#reading-status"),
    externalLink: {
      panel: document.querySelector("#reading-external"),
      destination: document.querySelector("#reading-external-target"),
      button: document.querySelector("#reading-external-open"),
      openWindow: (...args) => window.open(...args),
    },
    sourceEditor: source,
    getLocation: (index, snapshot) => controller.locateReading(index, snapshot, source.value),
    onNavigate: (location) => {
      viewport.scrollTop = Math.max(0, location.bounds.y - 16);
      update();
    },
  });
  painter = new FlowCanvasRenderer(canvas);
  controller = createPreviewController({
    createSession: createWorkerFlowSession,
    painter,
    readDocument: readFlowDocument,
    createAssets: (session) => {
      // Capture both authorizations for this manager generation. An old async
      // request must never borrow a later picker or embedded-image grant.
      const { sources: selected, embedded } = imageState.current;
      return selected.count || embedded ? new FlowImageAssets(session, {
        load: (request, context) => embedded && request.url.slice(0, 5).toLowerCase() === "data:"
          ? loadEmbeddedFlowImage(request, context) : selected.load(request, context),
        retainSourceBytes: true,
      }) : null;
    },
    onState(state) {
      canvasNavigation.update();
      readingControls.update(state);
      exportControls.update(state);
      verificationControls.update(state);
      if (state.status === "ready") {
        const frame = state.frame,
          images = state.images;
        extent.style.height = `${Math.max(viewport.clientHeight, frame.totalBounds.y + frame.totalBounds.height)}px`;
        const detail =
          images?.status === "loading"
            ? "Loading authorized images; text remains usable."
            : images?.status === "ready"
              ? `Images: ${images.loaded} loaded, ${images.failed} failed, ${images.skipped} unchanged or unauthorized.${images.errors.length ? ` First failure: ${images.errors[0].code}.` : ""}`
              : images?.status === "error"
                ? `Image loading: ${images.code}. Text remains available.`
                : "Image loading is disabled. Select files or enable embedded images to show them.";
        status.textContent = `Source ${frame.revision} · layout ${frame.layoutRevision} · ${frame.glyphs} viewport glyphs. ${detail}`;
      } else if (state.status === "error") {
        status.textContent = `${state.error.code}: ${state.error.message} Last successful pixels are unchanged; your source is still in the editor. Restart explicitly after worker loss.`;
      } else if (state.status === "busy")
        status.textContent = "Updating preview in the worker; source edits remain available.";
      else if (state.status === "disposed")
        status.textContent = "Preview stopped. Source remains in the editor.";
    },
  });
  update();
}
// Applied settings are owned by the independent source entrypoint. Reading,
// exporting and verification still retire immediately when its draft changes.
const unsubscribeSettings = renderSettings.subscribe(({ kind, settings }) => {
  exportControls?.invalidate("Publishing settings changed; prepare a fresh export.");
  verificationControls?.invalidate("PDF settings changed; verify the current layout again.");
  if (kind === "applied" && !suspended) updateNow(settings.preview);
});
function updateNow(preview = renderSettings.settings.preview) {
  if (!controller || controller.disposed) return;
  const width = Math.max(40, viewport.clientWidth),
    height = Math.max(40, viewport.clientHeight);
  canvas.style.width = `${width}px`;
  canvas.style.height = `${height}px`;
  try {
    controller.update({
      source: source.value,
      width,
      height,
      scrollY: viewport.scrollTop,
      ...preview,
      pixelRatio: Math.min(8, Math.max(1, window.devicePixelRatio || 1)),
    });
  } catch (error) {
    status.textContent = `${error.code ?? "PREVIEW_ERROR"}: ${error.message} Source retained.`;
  }
}
function update() {
  if (suspended || !controller || controller.disposed || scheduled) return;
  scheduled = requestAnimationFrame(() => {
    scheduled = 0;
    updateNow();
  });
}
const folderImages = createDirectoryImageControls({
  container: document.querySelector("#image-controls"),
  status: imageStatus,
  onChange(next) {
    files.value = "";
    changeImages(next);
  },
});
function changeImages(next) {
  imageState.replace(next, { embedded: embeddedImages.checked });
}
function applyImageState({ sources: next, embedded }) {
  // Change the grant only after admission succeeds. Restart clears published
  // pixels before disposing bitmaps, and invalidates old worker generations.
  exportControls?.invalidate();
  verificationControls?.invalidate();
  localSources = next;
  folderImages.restore?.(next);
  embeddedImages.checked = embedded;
  insertImages.disabled = next.count === 0;
  clearImages.disabled = next.count === 0 && !embeddedImages.checked;
  const localStatus = next.count
    ? next.rootName
      ? `${next.count} images authorized from ${next.rootName}; Markdown path: ${next.documentPath || "folder root"}. Nested references use this captured base. Nothing is uploaded.`
      : `${next.count} local image files authorized. Insert references or use their exact filenames. Nothing is uploaded.`
    : "No local images authorized.";
  imageStatus.textContent = `${localStatus} Embedded images are ${embeddedImages.checked ? "enabled" : "disabled"}. Network image loading is disabled.`;
  if (suspended || !controller) return;
  try {
    if (controller.disposed) start();
    else controller.restart();
    update();
  } catch (error) {
    // Authorization has changed even if the replacement renderer cannot start.
    // Never leave old pixels/export bytes presented as the new grant.
    controller?.dispose();
    painter?.clear();
    status.textContent = `Preview restart failed after image access changed: ${error.message}. Source remains available; restart the preview explicitly.`;
  }
}
const unsubscribeImages = imageState.subscribe(applyImageState);
files.addEventListener("change", () => {
  if (suspended) { files.value = ""; return; }
  try {
    const next = createLocalImageSources(files.files);
    folderImages.clear();
    changeImages(next);
  } catch (error) {
    imageStatus.textContent = `${error.code ?? "IMAGE_ERROR"}: ${error.message}. The previous grant is unchanged.`;
  }
});
clearImages.addEventListener("click", () => {
  files.value = "";
  embeddedImages.checked = false;
  folderImages.clear();
  imageState.revoke();
});
embeddedImages.addEventListener("change", () => {
  if (suspended) { embeddedImages.checked = false; return; }
  changeImages(localSources);
});
insertImages.addEventListener("click", () => {
  if (suspended || !localSources.count) return;
  source.setRangeText(
    `\n\n${localSources.references.join("\n\n")}\n`,
    source.selectionStart,
    source.selectionEnd,
    "end",
  );
  // Programmatic textarea edits must reach source downloads and autosave too.
  source.dispatchEvent(new Event("input", { bubbles: true }));
  source.focus();
});
source.addEventListener("fmd-document-replaced", (event) => {
  // A new file or recovered draft does not inherit the previous document's
  // image authorization or retained native payloads, even for matching names.
  files.value = "";
  exportControls?.invalidate();
  verificationControls?.invalidate();
  try {
    const before = imageState.current;
    // The independent source owner may have installed portable resources
    // already. A foreign replacement event still revokes the old selection.
    if (event.imageOwnership !== before) imageState.clearSelected();
    if (before === imageState.current && !event.imageOwnershipChanged)
      applyImageState(imageState.current);
    folderImages.restore?.(imageState.current.sources);
  } catch (error) {
    controller?.dispose();
    status.textContent = `Preview restart failed after source replacement: ${error.message}. Original Markdown remains available in the source controls.`;
  }
});
source.addEventListener("input", update);
viewport.addEventListener("scroll", update, { passive: true });
const observer = new ResizeObserver(update);
observer.observe(viewport);
restart.addEventListener("click", () => {
  if (suspended) return;
  if (controller?.disposed) start();
  else controller.restart();
  update();
});
window.addEventListener("pagehide", (event) => {
  suspended = true;
  canvasNavigation.suspend();
  controller?.dispose();
  readingControls?.dispose();
  exportControls?.dispose();
  verificationControls?.dispose();
  imageState.revoke();
  embeddedImages.checked = false;
  embeddedImages.disabled = true;
  files.value = "";
  folderImages.suspend();
  insertImages.disabled = clearImages.disabled = true;
  imageStatus.textContent = "Image access revoked while the page is suspended. Select files or enable embedded images again after returning.";
  if (!event.persisted) { folderImages.dispose(); canvasNavigation.dispose(); unsubscribeSettings(); unsubscribeImages(); }
  if (scheduled) cancelAnimationFrame(scheduled);
  scheduled = 0;
  observer.disconnect();
});
window.addEventListener("pageshow", (event) => {
  if (event.persisted) {
    suspended = false;
    embeddedImages.disabled = false;
    canvasNavigation.resume();
    folderImages.resume();
    observer.observe(viewport);
    start();
  }
});
applyImageState(imageState.current);
start();
