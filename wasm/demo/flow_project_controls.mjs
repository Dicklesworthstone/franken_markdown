// Source-project I/O shares the original-source owner. Portable projects read
// only the existing explicit image grant; neither format follows source URLs.
import { FlowError } from "../flow_session.mjs";
import { trackSourceAccess } from "./flow_document.mjs";
import { captureFlowProject, flowProjectDownload, readFlowProjectFile } from "./flow_project.mjs";
import { flowPortableProjectDownload, readPortableFlowProjectFile,
  consumePortableFlowProject, discardPortableFlowProject } from "./flow_portable_project.mjs";
import { getFlowImageState } from "./flow_image_state.mjs";

export function createFlowProjectControls({ root, sourceControls, settingsControls,
  renderSettings, replaceProject, confirmReplace, imageState,
  urls = root.defaultView.URL }) {
  const find = id => root.querySelector("#" + id);
  const source = find("source"), filename = find("source-filename"),
    open = find("open-flow-project"), prepare = find("prepare-flow-project"),
    portableOpen = find("open-flow-portable"), portablePrepare = find("prepare-flow-portable"),
    download = find("flow-project-download"), cancel = find("cancel-flow-project"),
    status = find("flow-project-status");
  if (![source, filename, open, prepare, download, cancel, status].every(Boolean)
      || typeof replaceProject !== "function" || typeof confirmReplace !== "function")
    throw new TypeError("Flow project controls and an explicit replacement handler are required.");
  imageState ??= getFlowImageState(source);
  let disposed = false, epoch = 0, reading = false, saving = false,
    pending = null, prepared = null, url = null, finishing = null;
  const composing = new Set(), listeners = [];
  const fail = (code, message) => { throw new FlowError(code, message); };
  const alive = () => { if (disposed) fail("SESSION_DISPOSED", "Flow project controls are disposed."); };
  const compositionBusy = () => composing.size > 0 || finishing !== null;
  function refresh() {
    if (disposed) return;
    open.disabled = reading || saving || compositionBusy() || access.blocked();
    prepare.disabled = compositionBusy();
    if (portableOpen) portableOpen.disabled = open.disabled;
    if (portablePrepare) portablePrepare.disabled = reading || saving || compositionBusy();
    cancel.disabled = pending === null && prepared === null;
  }
  function revoke() {
    prepared = null; download.hidden = true;
    download.removeAttribute("href"); download.removeAttribute("download");
    if (url !== null) { const previous = url; url = null; urls.revokeObjectURL(previous); }
  }
  function invalidate(message = "Document, settings or images changed. Prepare the project again.") {
    epoch++;
    const previous = pending; pending = null;
    previous?.controller.abort(new FlowError("STALE_PROJECT", "Project operation was superseded."));
    revoke();
    if (!disposed && message) status.textContent = message;
    refresh();
  }
  const access = trackSourceAccess([source, filename], () => invalidate("Source access changed; reopen or prepare the project again."));
  function capture() {
    alive();
    if (compositionBusy()) fail("EDITOR_BUSY", "Finish text composition before saving or reopening a Flow project.");
    return captureFlowProject(sourceControls.snapshot(), settingsControls.capture());
  }
  function matches(value, grant) {
    const current = capture();
    return (grant === undefined || imageState.current === grant)
      && current.document.source === value.document.source
      && current.document.filename === value.document.filename
      && JSON.stringify(current.settings) === JSON.stringify(value.settings);
  }
  function publish(output, value, grant, fence) {
    fence();
    const next = urls.createObjectURL(output.blob);
    try { fence(); } catch (error) { urls.revokeObjectURL(next); throw error; }
    url = next; prepared = { value, grant };
    download.href = url; download.download = output.filename;
    download.textContent = "Download " + output.filename; download.hidden = false;
    refresh();
    return output;
  }
  function prepareDownload() {
    const value = capture();
    invalidate("");
    const ticket = epoch, output = flowProjectDownload(value.document, value.settings);
    publish(output, value, undefined, () => {
      if (disposed || ticket !== epoch || !matches(value))
        fail("STALE_PROJECT", "Document changed while preparing its Flow project.");
    });
    status.textContent = "Source and applied publishing settings prepared. Click Download to save the project; images and permissions are excluded.";
    return output;
  }
  function begin(message) {
    alive(); access.synchronize();
    if (reading || saving) fail("DOCUMENT_BUSY", "The previous project or selected-image read has not settled.");
    const before = capture(), grant = imageState.current;
    invalidate("");
    const job = { epoch, before, grant, controller: new AbortController() };
    pending = job; status.textContent = message;
    return job;
  }
  function fence(job, replacing = false) {
    alive(); access.synchronize(); job.controller.signal.throwIfAborted();
    if (pending !== job || job.epoch !== epoch || (replacing && access.blocked())
        || !matches(job.before, job.grant))
      fail("STALE_PROJECT", "The source, settings or image grant changed; the project operation was discarded.");
  }
  function rethrow(job, error, replacing = false) {
    try { fence(job, replacing); }
    catch (stale) {
      if (pending === job && !disposed)
        invalidate("Source, settings or images changed; project work was discarded.");
      throw stale;
    }
    throw error;
  }
  async function preparePortableDownload() {
    const job = begin("Preparing source, publishing settings and selected image bytes…");
    saving = true; refresh();
    try {
      const output = await flowPortableProjectDownload(job.before.document, job.before.settings, job.grant,
        { signal: job.controller.signal, check: () => fence(job) });
      publish(output, job.before, job.grant, () => fence(job));
      status.textContent = "Portable project prepared with " + output.imageCount + " selected images ("
        + output.imageBytes + " bytes), including unused selections. Click Download to save it.";
      return output;
    } catch (error) {
      rethrow(job, error);
    } finally {
      if (pending === job) pending = null;
      // Keep the physical I/O slot occupied even after cancellation until the
      // File.arrayBuffer promise actually settles.
      saving = false; refresh();
    }
  }
  async function openFile(file, portable = false) {
    alive(); access.synchronize();
    if (access.blocked()) fail("EDITOR_BUSY", "Unlock the editor before reopening a Flow project.");
    const job = begin(portable ? "Reading and validating the portable source project…"
      : "Reading and validating the source project…");
    reading = true; refresh();
    let project;
    try {
      project = portable
        ? await readPortableFlowProjectFile(file, { signal: job.controller.signal, check: () => fence(job, true) })
        : await readFlowProjectFile(file);
      fence(job, true);
      const approved = await confirmReplace(project);
      fence(job, true);
      if (approved !== true) { status.textContent = "Project reopening declined; source, settings and images were kept."; return false; }
      const grant = portable ? consumePortableFlowProject(project, { authorizeImages: true }) : undefined;
      // Host installation is synchronous: validate source and settings before
      // the existing source owner replaces images, history and old downloads.
      if (replaceProject(project, grant) === false) {
        status.textContent = "Project replacement was declined; current work was kept.";
        return false;
      }
      status.textContent = portable
        ? "Portable Flow project reopened with its source, applied settings and "
          + project.resources.imageCount + " selected images (" + project.resources.imageBytes + " bytes)."
        : "Flow project reopened with its saved source and applied settings. Authorize its images again before publishing.";
      return true;
    } catch (error) {
      // A cancelled or superseded disk failure must not overwrite a newer
      // operation's status or restore any previously admitted resources.
      rethrow(job, error, true);
    } finally {
      if (project && portable) discardPortableFlowProject(project);
      if (pending === job) pending = null;
      reading = false; refresh();
    }
  }
  function report(error) {
    if (!disposed && error?.code !== "STALE_PROJECT")
      status.textContent = (error?.code ?? "PROJECT_ERROR") + ": " + (error?.message ?? "Project operation failed.") + " Current source, settings and images were retained.";
  }
  function listen(node, event, handler) {
    if (!node) return;
    node.addEventListener(event, handler);
    listeners.push(() => node.removeEventListener(event, handler));
  }
  for (const node of [source, filename]) {
    listen(node, "input", () => invalidate());
    listen(node, "compositionstart", () => {
      if (finishing !== null) clearTimeout(finishing);
      finishing = null; composing.add(node); invalidate("Finish text composition before saving or reopening a project.");
    });
    listen(node, "compositionend", () => {
      composing.delete(node);
      if (finishing !== null) clearTimeout(finishing);
      finishing = setTimeout(() => { finishing = null; refresh(); }, 0);
      invalidate("Text composition completed. Prepare or reopen the project when ready.");
    });
  }
  listen(source, "fmd-document-replaced", () => invalidate("Document replaced; prepare a project for the new source."));
  for (const [input, portable] of [[open, false], [portableOpen, true]]) listen(input, "change", () => {
    const file = input.files?.[0]; if (!file) return;
    void openFile(file, portable).catch(report).finally(() => { if (!disposed) input.value = ""; });
  });
  listen(prepare, "click", () => { try { prepareDownload(); } catch (error) { revoke(); report(error); refresh(); } });
  listen(portablePrepare, "click", () => { void preparePortableDownload().catch(report); });
  listen(cancel, "click", () => invalidate("Project operation cancelled; source, settings and images were kept."));
  listen(download, "click", event => {
    try {
      if (!prepared || !matches(prepared.value, prepared.grant))
        fail("STALE_PROJECT", "The prepared Flow project is no longer current.");
    } catch {
      event.preventDefault(); invalidate("Source, settings or images changed; prepare the project again before downloading.");
    }
  });
  const unsubscribe = renderSettings.subscribe(() => invalidate());
  const unsubscribeImages = imageState.subscribe(() => invalidate());
  revoke(); refresh();
  return Object.freeze({
    prepareDownload, preparePortableDownload, openFile,
    openPortableFile(file) { return openFile(file, true); },
    cancel() { invalidate("Project operation cancelled; source, settings and images were kept."); },
    dispose() {
      if (disposed) return;
      disposed = true; invalidate(""); access.dispose(); unsubscribe(); unsubscribeImages();
      if (finishing !== null) clearTimeout(finishing);
      finishing = null; composing.clear();
      for (const remove of listeners) remove();
      open.disabled = prepare.disabled = cancel.disabled = true;
      if (portableOpen) portableOpen.disabled = true;
      if (portablePrepare) portablePrepare.disabled = true;
    },
  });
}
