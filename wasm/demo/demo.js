import { createWorkerRenderer } from "../document_worker.mjs";
import { documentName, markdownDownload, readMarkdownFile, trackSourceAccess } from "./flow_document.mjs";
import { captureDocumentImageFiles } from "./local_image_sources.mjs";
import { createDraftControls } from "./flow_draft_controls.mjs";
import { openDraftStore } from "./flow_draft_store.mjs";
import { createDemoWorkspaceWorker } from "./demo_workspace_worker.mjs";
import { createDemoFileControls } from "./demo_file_controls.mjs";
import { normalizePdfPage } from "../pdf_page.mjs";

const pageFields = {
  pdfPageSize: "#pdf-page-size", pdfOrientation: "#pdf-orientation",
  pdfWidth: "#pdf-width", pdfHeight: "#pdf-height",
  pdfMarginTop: "#pdf-margin-top", pdfMarginRight: "#pdf-margin-right",
  pdfMarginBottom: "#pdf-margin-bottom", pdfMarginLeft: "#pdf-margin-left",
};
function invalidPublishing(message) {
  return Object.assign(new TypeError(message), { code: "INVALID_OPTIONS" });
}
function selectedPage(snapshot) {
  const page = {}, size = snapshot.pdfPageSize ?? "", orientation = snapshot.pdfOrientation ?? "";
  const number = key => {
    const value = (snapshot[key] ?? "").trim();
    if (!value) return undefined;
    if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(value))
      throw invalidPublishing("Paper dimensions and margins must be numbers in points (72 per inch).");
    return Number(value);
  };
  if (size === "custom") {
    const widthPt = number("pdfWidth"), heightPt = number("pdfHeight");
    if (widthPt === undefined || heightPt === undefined)
      throw invalidPublishing("Enter both custom paper dimensions in points.");
    page.size = { widthPt, heightPt };
  } else if (size) {
    page.size = size;
  }
  // Disabled custom dimensions remain available when switching back to Custom,
  // but named paper owns its dimensions while selected.
  if (orientation) page.orientation = orientation;
  const margins = {};
  for (const [field, side] of [["pdfMarginTop", "topPt"], ["pdfMarginRight", "rightPt"],
    ["pdfMarginBottom", "bottomPt"], ["pdfMarginLeft", "leftPt"]]) {
    const value = number(field);
    if (value !== undefined) margins[side] = value;
  }
  if (Object.keys(margins).length) page.margins = margins;
  // Preserve omitted settings and the original bindings for untouched defaults.
  return normalizePdfPage(Object.keys(page).length ? page : undefined);
}

const sampleMarkdown = `# franken_markdown demo

This preview is rendered by the same browser package API that applications use.

| Item | Status | Notes |
|---|:---:|---|
| HTML | ready | Self-contained preview with embedded subset fonts |
| PDF | ready | Deterministic bytes, tagged text, links, and outlines |
| WASM | first-class | No filesystem, process, threads, or network in the core |

> Blockquotes, tables, links, lists, and code blocks use the default theme.

\`\`\`rust
fn main() {
    println!("render markdown");
}
\`\`\`

- Toggle the serif font for long-form reading.
- Disable dark CSS if the host page needs a fixed light palette.
- Download a PDF generated from the same Markdown source.
`;

// Renderer/storage seams are for host integration and controller tests, never
// selected by page content. The production renderer only starts module workers.
export function createDemoController(doc, win, factory = createWorkerRenderer, {
  openStore = () => openDraftStore({ indexedDB: win.indexedDB, name: "franken-markdown-demo-source-draft-v1" }),
  draftDelayMs = 400,
  workspaceFactory = createDemoWorkspaceWorker,
} = {}) {
  const els = {};
  for (const [key, selector] of Object.entries({
    downloadMarkdown: "#download-markdown", openMarkdown: "#open-markdown", markdownFile: "#markdown-file", fileStatus: "#file-status",
    markdown: "#markdown", render: "#render", downloadPdf: "#download-pdf", downloadHtml: "#download-html",
    preview: "#preview", diagnostics: "#diagnostics", status: "#status",
    sourceSize: "#source-size", previewMeta: "#preview-meta", font: "#font",
    darkMode: "#dark-mode", profile: "#profile", title: "#title", author: "#author", customCss: "#custom-css",
    allowHtml: "#allow-html", lineNumbers: "#line-numbers",
    imageFiles: "#image-files", imageFolder: "#image-folder", imageDocumentPath: "#image-document-path",
    applyImageFolder: "#apply-image-folder", clearImages: "#clear-images", cancelImages: "#cancel-images",
    imageStatus: "#image-status", imageReferences: "#image-references", imageFolderHelp: "#image-folder-help",
    rememberDraft: "#remember-draft", refreshDraft: "#refresh-draft", restoreDraft: "#restore-draft",
    forgetDraft: "#forget-draft", saveDraft: "#save-draft", draftStatus: "#draft-status",
    prepareWorkspace: "#prepare-workspace", cancelWorkspace: "#cancel-workspace",
    downloadWorkspace: "#download-workspace", workspaceStatus: "#workspace-status",
  })) {
    els[key] = doc.querySelector(selector);
    if (!els[key]) throw new Error(`franken_markdown demo is missing required element ${selector}`);
  }
  // Hosts using the older demo template can keep its HTML/PDF-only controls.
  // Once the publishing panel is present, require its complete control group.
  const publishing = doc.querySelector("#publishing-controls");
  if (publishing) {
    for (const [key, selector] of Object.entries({ ...pageFields,
      prepareEpub: "#prepare-epub", prepareSvg: "#prepare-svg", cancelPublication: "#cancel-publication",
      downloadPublication: "#download-publication", publicationStatus: "#publication-status",
    })) {
      els[key] = doc.querySelector(selector);
      if (!els[key]) throw new Error(`franken_markdown demo is missing required element ${selector}`);
    }
  }
  els.appearance = doc.querySelector("#appearance");
  const verifyPdfButton = publishing && doc.querySelector("#verify-pdf");
  let alive = true, suspended = false, composing = false, generation = 0;
  let timer = null, lastPdfUrl = null, lastHtmlUrl = null, preparedHtml = null, observed = null;
  let fileJob = null, cleanSource, originalSource, sourceFilename = "franken-markdown.md";
  let sourceRevision = 0, sourceIdentity = 0, directFiles = null, directSourcePending = false;
  let sourceDownload = null, sourceDownloadId = 0;
  let imageAssets = [], imageJob = null;
  let workspaceJob = null, workspaceOutput = null, workspaceSequence = 0;
  let publicationJob = null, publicationOutput = null, publicationSequence = 0;
  let drafts = null;
  // Source intent has a separate channel: starting a file read or composition
  // fences recovery without pretending that the textarea has already changed.
  const sourceChanges = new EventTarget(), filenameChanges = new EventTarget();
  const sourceAccess = trackSourceAccess([els.markdown], refreshSourceControls);
  const directorySupported = "webkitdirectory" in els.imageFolder;
  const clients = { html: null, pdf: null }, jobs = { html: null, pdf: null }, listeners = [];
  const fields = ["markdown", "font", "darkMode", "profile", "title", "author", "customCss", "allowHtml", "lineNumbers",
    ...(els.appearance ? ["appearance"] : []), ...(publishing ? Object.keys(pageFields) : [])];
  const raw = () => Object.fromEntries(fields.map(key =>
    [key, key === "allowHtml" || key === "lineNumbers" ? els[key].checked
      // Number inputs can display an unfinished value while value is empty.
      // Keep that distinct from an intentionally blank renderer default.
      : Object.hasOwn(pageFields, key) && els[key].validity?.badInput ? "\0invalid-number" : els[key].value]));
  const unchanged = expected => {
    const current = raw();
    return fields.every(key => current[key] === expected[key]);
  };
  const current = (kind, job) => alive && !suspended && !composing && !imageJob && jobs[kind] === job
    && generation === job.generation && unchanged(job.raw);
  const listen = (target, event, handler) => {
    target.addEventListener(event, handler);
    listeners.push([target, event, handler]);
  };
  function refreshSourceControls() {
    const blocked = !alive || suspended || composing;
    // Read-only source remains downloadable; only replacement needs edit access.
    els.downloadMarkdown.disabled = blocked;
    els.openMarkdown.disabled = els.markdownFile.disabled = blocked || sourceAccess.blocked();
  }
  function status(message) {
    els.render.textContent = jobs.html ? "Cancel render" : "Render";
    els.downloadPdf.textContent = jobs.pdf ? "Cancel PDF" : "Download PDF";
    els.render.disabled = els.downloadPdf.disabled = !alive || suspended || composing || imageJob !== null;
    refreshSourceControls();
    els.status.textContent = jobs.html && jobs.pdf ? "rendering HTML and PDF in workers"
      : jobs.html ? "rendering HTML in worker" : jobs.pdf ? "rendering PDF in worker" : message;
    refreshImageControls();
    refreshWorkspaceControls();
    refreshPublicationControls();
    directFiles?.refresh();
  }
  function refreshPublicationControls() {
    if (!publishing) return;
    const blocked = !alive || suspended || composing || imageJob !== null || fileJob !== null || directSourcePending;
    els.prepareEpub.disabled = els.prepareSvg.disabled = blocked || publicationJob !== null;
    if (verifyPdfButton) verifyPdfButton.disabled = blocked || publicationJob !== null;
    els.cancelPublication.disabled = blocked || publicationJob === null;
    els.pdfWidth.disabled = els.pdfHeight.disabled = els.pdfPageSize.value !== "custom";
  }
  function publicationFresh(captured) {
    return alive && !suspended && !composing && !imageJob && !fileJob && !directSourcePending
      && captured.sequence === publicationSequence && captured.generation === generation
      && captured.images === imageAssets && unchanged(captured.raw);
  }
  function releasePublication(output) {
    if (publicationOutput === output) {
      publicationOutput = null;
      if (publishing) {
        els.downloadPublication.hidden = true;
        els.downloadPublication.removeAttribute("href");
        els.downloadPublication.removeAttribute("download");
      }
    }
    if (output && !output.revoked) { output.revoked = true; win.URL.revokeObjectURL(output.url); }
  }
  function retirePublication(message = "The source, settings or image access changed. Prepare a fresh publication or PDF report.") {
    const sequence = ++publicationSequence, previous = publicationJob, output = publicationOutput;
    publicationJob = null;
    releasePublication(output);
    previous?.abort.abort();
    previous?.client?.dispose();
    if (sequence === publicationSequence) {
      if (publishing && (previous || output) && message) els.publicationStatus.textContent = message;
      refreshPublicationControls();
    }
    return sequence;
  }
  function cancelPublication() {
    if (!publicationJob) return false;
    retirePublication("Publication cancelled. Prepare it again when you are ready.");
    return true;
  }
  async function preparePublication(format) {
    if (!publishing || !alive || suspended || composing || imageJob || fileJob || directSourcePending) return false;
    const sequence = retirePublication();
    if (sequence !== publicationSequence || !alive || suspended || composing || imageJob || fileJob || directSourcePending) return false;
    const captured = { sequence, raw: raw(), generation, images: imageAssets };
    const job = { ...captured, abort: new AbortController(), client: null };
    publicationJob = job;
    const fresh = () => publicationJob === job && publicationFresh(job);
    let candidate = null, published = null;
    const verifying = format === "pdf-verification";
    els.publicationStatus.textContent = verifying ? "Checking the configured PDF layout…"
      : `Preparing ${format.toUpperCase()} in a worker. Editing remains available.`;
    refreshPublicationControls();
    try {
      const requested = options(verifying ? "pdf" : format, captured.raw, captured.images);
      const client = factory({ maxPendingOperations: 1, maxPendingBytes: 64 * 1024 * 1024 });
      if (!fresh()) { client.dispose(); return false; }
      job.client = client;
      const base = captured.raw.title.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "franken-markdown";
      const control = { signal: job.abort.signal };
      let blob, filename, downloadLabel, summary;
      if (verifying) {
        if (typeof client.verifyPdf !== "function")
          throw Object.assign(new Error("PDF verification requires a matching renderer package."), { code: "UNSUPPORTED_WASM_PACKAGE" });
        const report = await client.verifyPdf(captured.raw.markdown, requested, control);
        if (!fresh()) return false;
        blob = new Blob([JSON.stringify(report)], { type: "application/json" });
        filename = base + ".pdf-verification.json";
        downloadLabel = "Download PDF verification report";
        const count = report.findings.length;
        summary = `PDF layout checked. ${report.page_count} ${report.page_count === 1 ? "page" : "pages"}, ${count} ${count === 1 ? "finding" : "findings"}.`
          + (count ? ` First finding: ${report.findings[0].code} — ${report.findings[0].detail}` : "");
      } else {
        const output = await client.render(format, captured.raw.markdown, requested, control);
        if (!fresh()) return false;
        blob = output.blob();
        filename = output.filename(base);
        downloadLabel = `Download ${format.toUpperCase()} (${output.bytes.byteLength.toLocaleString()} bytes)`;
        const first = output.diagnostics[0];
        summary = `${format.toUpperCase()} ready. ${output.diagnostics.length} renderer diagnostics.`
          + (first ? ` First ${first.severity}: ${first.message}` : " Click Download to save the publication.");
      }
      if (!fresh()) return false;
      candidate = { captured, url: win.URL.createObjectURL(blob), revoked: false };
      if (!fresh()) { releasePublication(candidate); return false; }
      publicationOutput = candidate;
      els.downloadPublication.href = candidate.url;
      els.downloadPublication.download = filename;
      els.downloadPublication.textContent = downloadLabel;
      els.downloadPublication.hidden = false;
      if (!fresh() || publicationOutput !== candidate) { releasePublication(candidate); return false; }
      els.publicationStatus.textContent = summary;
      published = candidate;
    } catch (error) {
      if (candidate) releasePublication(candidate);
      if (fresh()) els.publicationStatus.textContent = `${error?.code ?? "PUBLICATION_FAILED"}: ${error instanceof Error ? error.message : "Publication failed."}`;
    } finally {
      if (publicationJob === job) {
        publicationJob = null;
        if (!publicationFresh(job)) {
          releasePublication(publicationOutput?.captured === captured ? publicationOutput : null);
          els.publicationStatus.textContent = "The source, settings or image access changed during publication. Prepare it again.";
        }
        refreshPublicationControls();
      }
      job.client?.dispose(); // A completed publication does not retain another WASM heap.
    }
    if (published && publicationOutput === published && publicationFresh(captured)) return true;
    if (published) {
      releasePublication(published);
      if (captured.sequence === publicationSequence && alive)
        els.publicationStatus.textContent = "The source, settings or image access changed during publication. Prepare it again.";
    }
    return false;
  }
  function refreshWorkspaceControls() {
    const blocked = !alive || suspended || composing || imageJob !== null || fileJob !== null || directSourcePending;
    els.prepareWorkspace.disabled = blocked || workspaceJob !== null;
    els.cancelWorkspace.disabled = blocked || workspaceJob === null;
  }
  function workspaceFresh(captured) {
    return alive && !suspended && !composing && !imageJob && !fileJob && !directSourcePending
      && captured.sequence === workspaceSequence && captured.generation === generation
      && captured.images === imageAssets && unchanged(captured.raw);
  }
  function releaseWorkspaceOutput(output) {
    if (workspaceOutput === output) {
      workspaceOutput = null;
      els.downloadWorkspace.hidden = true;
      els.downloadWorkspace.removeAttribute("href");
      els.downloadWorkspace.removeAttribute("download");
    }
    if (output && !output.revoked) { output.revoked = true; win.URL.revokeObjectURL(output.url); }
  }
  function retireWorkspace(message = "The source, settings or image access changed. Prepare the editable workspace again.") {
    const sequence = ++workspaceSequence, previous = workspaceJob, output = workspaceOutput;
    workspaceJob = null; // Retire authority before abort/disposal callbacks run.
    releaseWorkspaceOutput(output);
    previous?.abort.abort();
    previous?.client?.dispose();
    if (sequence === workspaceSequence) {
      if ((previous || output) && message) els.workspaceStatus.textContent = message;
      refreshWorkspaceControls();
    }
    return sequence;
  }
  function cancelWorkspace() {
    if (!workspaceJob) return false;
    retireWorkspace("Workspace preparation cancelled. Prepare again when you are ready.");
    return true;
  }
  async function prepareWorkspace() {
    if (!alive || suspended || composing || imageJob || fileJob || directSourcePending) return false;
    const sequence = retireWorkspace();
    if (sequence !== workspaceSequence || !alive || suspended || composing || imageJob || fileJob || directSourcePending) return false;
    const captured = { sequence, raw: raw(), generation, images: imageAssets, source: sourceDocument().source };
    const job = { ...captured, abort: new AbortController(), client: null };
    workspaceJob = job;
    const fresh = () => workspaceJob === job && workspaceFresh(job);
    let published = null, candidate = null;
    els.workspaceStatus.textContent = "Preparing an editable workspace in a worker: loading the packaged engine, then bundling this source, settings and authorized images…";
    refreshWorkspaceControls();
    try {
      const client = workspaceFactory();
      if (!fresh()) { client.dispose(); return false; }
      job.client = client;
      const output = await client.prepare(captured.source,
        { ...options("pdf", captured.raw, captured.images), customCss: captured.raw.customCss },
        { signal: job.abort.signal });
      if (!fresh()) return false;
      const blob = output.blob();
      if (!fresh()) return false;
      candidate = { captured, url: win.URL.createObjectURL(blob), revoked: false };
      if (!fresh()) { releaseWorkspaceOutput(candidate); return false; }
      const base = captured.raw.title.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "franken-markdown";
      workspaceOutput = candidate;
      els.downloadWorkspace.href = candidate.url;
      els.downloadWorkspace.download = `${base.slice(0, 80)}.workspace.html`;
      els.downloadWorkspace.hidden = false;
      if (!fresh() || workspaceOutput !== candidate) { releaseWorkspaceOutput(candidate); return false; }
      const findings = output.diagnostics.slice(0, 8).map(item => `${item.severity} ${item.start}-${item.end}: ${item.message}`);
      els.workspaceStatus.textContent = `Editable workspace ready (${output.bytes.byteLength.toLocaleString()} bytes). Download it, then open the HTML file to keep editing and export PDF offline.`
        + (findings.length ? ` Native render findings: ${findings.join("; ")}${output.diagnostics.length > findings.length ? `; ${output.diagnostics.length - findings.length} more.` : ""}` : "");
      published = candidate;
    } catch (error) {
      if (candidate) releaseWorkspaceOutput(candidate);
      if (fresh()) els.workspaceStatus.textContent = `${error?.code ?? "WORKSPACE_PREPARATION_FAILED"}: ${error instanceof Error ? error.message : "The workspace could not be prepared."}`;
    } finally {
      if (workspaceJob === job) {
        workspaceJob = null;
        if (!workspaceFresh(job)) {
          releaseWorkspaceOutput(workspaceOutput?.captured === captured ? workspaceOutput : null);
          els.workspaceStatus.textContent = "The source, settings or image access changed during preparation. Prepare the editable workspace again.";
        }
        refreshWorkspaceControls();
      }
      job.client?.dispose(); // Do not keep a second WASM heap after publication.
    }
    if (published && workspaceOutput === published && workspaceFresh(captured)) return true;
    if (published) {
      releaseWorkspaceOutput(published);
      if (captured.sequence === workspaceSequence && alive)
        els.workspaceStatus.textContent = "The source, settings or image access changed during preparation. Prepare the editable workspace again.";
    }
    return false;
  }
  function refreshImageControls() {
    const blocked = !alive || suspended || composing;
    els.imageFiles.disabled = blocked;
    els.imageFolder.disabled = els.imageDocumentPath.disabled = blocked || !directorySupported;
    els.applyImageFolder.disabled = els.imageFolder.disabled || !els.imageFolder.files?.length;
    els.clearImages.disabled = blocked || (!imageAssets.length && !imageJob);
    els.cancelImages.disabled = blocked || imageJob === null;
  }
  function retireImageImport(message) {
    const previous = imageJob;
    imageJob = null;
    if (!previous) return false;
    win.clearTimeout(previous.timer);
    previous.abort.abort();
    if (message && alive) els.imageStatus.textContent = message;
    refreshImageControls();
    return true;
  }
  function releaseImages() {
    retireImageImport();
    imageAssets = [];
    els.imageFiles.value = els.imageFolder.value = els.imageDocumentPath.value = "";
    els.imageReferences.textContent = "";
    els.imageStatus.textContent = "Image access revoked. Select images again to include them in previews and exports.";
    refreshImageControls();
  }
  function clearImages() {
    if (!alive) return false;
    releaseImages();
    schedulePreview(true);
    return true;
  }
  function cancelImages() {
    if (!alive || !retireImageImport("Image loading cancelled. The previous image selection is retained.")) return false;
    schedulePreview(true);
    return true;
  }
  async function importImages(files, { folder = false, documentPath = "" } = {}) {
    if (!alive || suspended || composing) return false;
    // A new selection retires old publications immediately. The previous grant
    // survives until the complete new selection is admitted and read.
    invalidate();
    const job = { raw: raw(), generation, abort: new AbortController() };
    imageJob = job;
    const owns = () => alive && !suspended && imageJob === job;
    const fresh = () => owns() && !composing && generation === job.generation && unchanged(job.raw);
    els.imageStatus.textContent = "Reading selected images; rendering resumes when the complete selection is ready…";
    status("reading local images");
    try {
      const selected = captureDocumentImageFiles(files, { folder, documentPath });
      job.timer = win.setTimeout(() => {
        if (!owns()) return;
        retireImageImport("Image loading timed out. The previous selection is retained; choose the files again to retry.");
        schedulePreview(true);
      }, 30000);
      const assets = await selected.read(job.abort.signal);
      if (!fresh()) {
        if (owns()) els.imageStatus.textContent = "The draft changed during image loading; nothing was installed. Choose the images again.";
        return false;
      }
      imageAssets = assets;
      els.imageReferences.textContent = selected.references.join("\n");
      els.imageFiles.value = els.imageFolder.value = "";
      els.imageStatus.textContent = `${selected.count} local image${selected.count === 1 ? "" : "s"} authorized (${selected.totalBytes.toLocaleString()} bytes).`
        + (folder ? ` Paths are relative to ${documentPath || "the selected folder root"}.` : " Paths use the selected filenames.")
        + " Preview and HTML/PDF/EPUB/SVG exports use these same bytes. Check the render diagnostics for unsupported or invalid images.";
      return true;
    } catch (error) {
      if (owns()) els.imageStatus.textContent = `${error?.code ?? "IMAGE_READ_ERROR"}: ${error instanceof Error ? error.message : "Images could not be read."} The previous image selection is retained.`;
      return false;
    } finally {
      if (imageJob === job) {
        win.clearTimeout(job.timer);
        imageJob = null;
        schedulePreview(true);
      }
    }
  }
  function diagnostics(items) {
    els.diagnostics.replaceChildren();
    for (const diagnostic of items.length ? items : [{ severity: "empty", message: "No diagnostics." }]) {
      const item = doc.createElement("li");
      item.className = diagnostic.severity === "empty" ? "empty" : diagnostic.severity === "error" ? "error" : "";
      item.textContent = diagnostic.severity === "empty" ? diagnostic.message
        : `${diagnostic.severity} ${diagnostic.start}-${diagnostic.end}: ${diagnostic.message}`;
      els.diagnostics.appendChild(item);
    }
  }
  function errorMessage(error) {
    els.diagnostics.replaceChildren();
    const item = doc.createElement("li");
    item.className = "error";
    item.textContent = `${error?.code ? `${error.code}: ` : ""}${error instanceof Error ? error.message : String(error)}`;
    els.diagnostics.appendChild(item);
  }
  function clearTimer() {
    if (timer !== null) win.clearTimeout(timer);
    timer = null;
  }
  function revokePdf() {
    if (lastPdfUrl !== null) win.URL.revokeObjectURL(lastPdfUrl);
    lastPdfUrl = null;
  }
  function retireSourceDownload(output) {
    if (output && !output.revoked) {
      output.revoked = true;
      win.URL.revokeObjectURL(output.url);
    }
  }
  function revokeMarkdown() {
    const previous = sourceDownload;
    sourceDownload = null;
    retireSourceDownload(previous);
  }
  function revokeHtml() {
    preparedHtml = null;
    els.downloadHtml.hidden = true;
    els.downloadHtml.removeAttribute("href");
    els.downloadHtml.removeAttribute("download");
    if (lastHtmlUrl !== null) win.URL.revokeObjectURL(lastHtmlUrl);
    lastHtmlUrl = null;
  }
  function cancel(kind) {
    const job = jobs[kind];
    jobs[kind] = null; // Fence publication before abort listeners can settle work.
    if (job) {
      job.abort.abort();
      clients[kind]?.dispose();
      clients[kind] = null;
    }
  }
  function invalidate() {
    if (fileJob) {
      fileJob = null;
      els.fileStatus.textContent = "File opening cancelled because the draft or page changed. Choose the file again.";
    }
    retireImageImport("Image loading cancelled because the draft or page changed. Choose the images again.");
    generation++;
    clearTimer();
    cancel("html");
    cancel("pdf");
    retirePublication();
    retireWorkspace();
    revokeHtml();
    revokePdf();
    revokeMarkdown();
    els.preview.srcdoc = "";
    els.previewMeta.textContent = "preview out of date";
  }
  function options(kind, snapshot, images) {
    const common = { font: snapshot.font, darkMode: snapshot.darkMode,
      ...(snapshot.appearance ? { appearance: snapshot.appearance } : {}),
      ...(snapshot.profile === "" ? {} : { profile: snapshot.profile }),
      ...(images.length ? { pdfImages: images } : {}) };
    const title = snapshot.title.trim() || undefined;
    const customCss = snapshot.customCss.trim() ? snapshot.customCss : undefined;
    if (kind === "epub" || kind === "svg") {
      if (snapshot.allowHtml)
        throw invalidPublishing(`${kind.toUpperCase()} exports do not support Allow raw HTML. Turn it off before preparing this publication.`);
      return kind === "svg" ? common
        : { ...common, title, author: snapshot.author.trim() || undefined, customCss };
    }
    if (kind === "html") return { ...common, title,
      ...(snapshot.author === "" ? {} : { author: snapshot.author }),
      allowRawHtml: snapshot.allowHtml, customCss };
    const page = selectedPage(snapshot);
    return { ...common, title, allowRawHtml: snapshot.allowHtml,
      author: snapshot.author.trim() || undefined, codeLineNumbers: snapshot.lineNumbers,
      metadataEpochSeconds: 1700000000, ...(page === undefined ? {} : { page }) };
  }
  async function run(kind) {
    if (!alive || suspended || composing || imageJob) return false;
    if (kind === "html") clearTimer();
    cancel(kind);
    const captured = raw();
    if (kind === "html") observed = captured;
    if (!captured.markdown.trim()) {
      invalidate();
      els.previewMeta.textContent = "empty source";
      diagnostics([]);
      status("empty source");
      return false;
    }
    const job = { raw: captured, generation, images: imageAssets, abort: new AbortController() };
    jobs[kind] = job;
    if (kind === "html") {
      revokeHtml();
      els.preview.srcdoc = "";
      els.previewMeta.textContent = "rendering";
    }
    status("");
    let completion = "render failed";
    try {
      const requested = options(kind, captured, job.images);
      if (!clients[kind] || clients[kind].disposed)
        clients[kind] = factory({ maxPendingOperations: 1, maxPendingBytes: 64 * 1024 * 1024 });
      const output = await clients[kind].render(kind, captured.markdown, requested, { signal: job.abort.signal });
      if (!current(kind, job)) {
        if (jobs[kind] === job) {
          els.preview.srcdoc = "";
          els.previewMeta.textContent = "source or settings changed; render again";
        }
        return false;
      }
      if (kind === "html") {
        // The existing preview iframe remains sandboxed. Worker output is not
        // inserted into the host DOM, and exporting does not grant raw HTML trust.
        const text = output.text();
        const base = captured.title.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "franken-markdown";
        const filename = output.filename(base);
        const url = win.URL.createObjectURL(output.blob());
        if (!current(kind, job)) { win.URL.revokeObjectURL(url); return false; }
        lastHtmlUrl = url;
        preparedHtml = { raw: captured, generation: job.generation };
        els.preview.srcdoc = text;
        els.downloadHtml.href = url;
        els.downloadHtml.download = filename;
        els.downloadHtml.hidden = false;
      } else {
        revokePdf();
        const url = win.URL.createObjectURL(output.blob());
        if (!current(kind, job)) { win.URL.revokeObjectURL(url); return false; }
        lastPdfUrl = url;
        const link = doc.createElement("a");
        link.href = url;
        const base = captured.title.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "franken-markdown";
        link.download = output.filename(base);
        try {
          doc.body.appendChild(link);
          if (!current(kind, job)) { revokePdf(); return false; }
          link.click();
        } finally { link.remove(); }
      }
      els.previewMeta.textContent = `${output.sourceLength} source bytes -> ${output.bytes.byteLength} ${kind} bytes`;
      diagnostics(output.diagnostics);
      completion = kind === "pdf" ? "PDF ready" : "ready";
      return true;
    } catch (error) {
      if (current(kind, job)) errorMessage(error);
      return false;
    } finally {
      if (jobs[kind] === job) {
        jobs[kind] = null;
        status(unchanged(captured) ? completion : "source or settings changed; render again");
      }
    }
  }
  function schedulePreview(force = false) {
    if (!alive || suspended) return;
    // A textarea's blur can emit change after its input preview has completed.
    // Retiring that identical result would consume the first download click.
    if (!force && observed && unchanged(observed)) return;
    observed = raw();
    invalidate();
    els.sourceSize.textContent = `${new TextEncoder().encode(els.markdown.value).byteLength} bytes`;
    status(composing ? "composing text" : "waiting for edits");
    if (!composing) timer = win.setTimeout(() => { timer = null; void run("html"); }, 180);
  }
  function sourceDocument() {
    return { filename: sourceFilename,
      source: els.markdown.value === cleanSource ? originalSource : els.markdown.value };
  }
  function sourceChanged() {
    if (alive && !suspended) {
      sourceRevision++;
      sourceChanges.dispatchEvent(new Event("input"));
    }
  }
  function requireReplacement() {
    sourceAccess.synchronize();
    if (!alive || suspended || composing || sourceAccess.blocked())
      throw Object.assign(new Error("Finish text composition and unlock the active editor before replacing Markdown."), { code: "SOURCE_BUSY" });
  }
  function replaceSource(next, action) {
    requireReplacement();
    const accessRevision = sourceAccess.synchronize(), identity = ++sourceIdentity, revision = sourceRevision;
    directFiles?.replaced(); // An import/recovery never inherits an older file handle.
    fileJob = null;
    els.markdown.value = next.source;
    cleanSource = els.markdown.value; // Browsers normalize CR/CRLF in textareas.
    originalSource = next.source;
    sourceFilename = next.filename;
    els.title.value = next.filename.replace(/\.(md|markdown|txt)$/i, "") || next.filename;
    // A source-only import/recovery does not carry the previous document's grammar.
    els.profile.value = "";
    els.allowHtml.checked = false;
    releaseImages();
    // Even an identical import/recovery is a replacement. Retire exports
    // before notifying draft storage and Document Lab through input listeners.
    schedulePreview(true);
    els.markdown.dispatchEvent(new Event("input", { bubbles: true }));
    els.markdown.focus();
    const installed = sourceDocument();
    if (!alive || suspended || composing || sourceIdentity !== identity || sourceRevision !== revision + 1
      || sourceAccess.synchronize() !== accessRevision || sourceAccess.blocked()
      || installed.filename !== next.filename || installed.source !== next.source)
      throw Object.assign(new Error("The editor changed during source replacement. Its newer state is retained; no file connection was adopted."), { code: "STALE_SOURCE" });
    els.fileStatus.textContent = `${action} ${next.filename}. Raw HTML is off. Select its local images below to include them in the preview and exports.`;
  }
  function renameSource(filename) {
    requireReplacement();
    const accessRevision = sourceAccess.synchronize(), identity = sourceIdentity, revision = sourceRevision, source = sourceDocument().source;
    sourceFilename = documentName(filename);
    sourceDownloadId++;
    revokeMarkdown();
    filenameChanges.dispatchEvent(new Event("input"));
    const current = sourceDocument();
    if (!alive || suspended || composing || identity !== sourceIdentity || revision !== sourceRevision
      || sourceAccess.synchronize() !== accessRevision || sourceAccess.blocked()
      || current.source !== source || current.filename !== filename)
      throw Object.assign(new Error("The saved file was verified, but the editor changed while naming it. Choose the file again to reconnect."), { code: "STALE_SOURCE" });
  }
  function applyReviewedSource(next, expected) {
    requireReplacement();
    const before = sourceDocument();
    if (before.filename !== expected.filename || before.source !== expected.source || next.filename !== before.filename)
      throw Object.assign(new Error("The editor changed after this file review. Review the current source again."), { code: "STALE_SOURCE" });
    if (next.source === before.source) return;
    const accessRevision = sourceAccess.synchronize(), identity = sourceIdentity, revision = sourceRevision;
    // This edits the current document. Keep its title, dialect, publishing
    // settings and explicit image grants; an Open/Reload transaction replaces
    // those instead. Anchor the exact reviewed bytes before textarea newline
    // normalization so source download and a later Save retain BOM/CRLF.
    els.markdown.value = next.source;
    cleanSource = els.markdown.value;
    originalSource = next.source;
    schedulePreview(true);
    els.markdown.dispatchEvent(new Event("input", { bubbles: true }));
    els.markdown.focus();
    const installed = sourceDocument();
    if (!alive || suspended || composing || sourceIdentity !== identity || sourceRevision !== revision + 1
      || sourceAccess.synchronize() !== accessRevision || sourceAccess.blocked()
      || installed.filename !== next.filename || installed.source !== next.source)
      throw Object.assign(new Error("The editor changed while applying the file review. Its newer state is retained; reopen the file to reconnect."), { code: "STALE_SOURCE" });
    els.fileStatus.textContent = `File review applied to ${next.filename}. Settings and local image access are retained. Use Save current file to write any unsaved changes.`;
  }
  function startFiles() {
    try {
      directFiles = createDemoFileControls({
        root: doc, window: win, sourceEditor: els.markdown,
        readDocument: sourceDocument, replaceDocument: next => replaceSource(next, "Opened"),
        renameDocument: renameSource, applySource: applyReviewedSource, downloadMarkdown,
        isBlocked: () => !alive || suspended || composing || fileJob !== null,
        beforeOpen() {
          requireReplacement();
          sourceChanged(); // Retire a pending browser-draft restore before the picker.
          cancelImages();
          retirePublication("File opening started. Prepare a fresh publication after the source is ready.");
          retireWorkspace("File opening started. Prepare the editable workspace after the source is ready.");
        },
        beforeApply() {
          requireReplacement();
          sourceChanged(); // Retire a delayed browser-draft restore before disk reread.
        },
        onState(state) {
          directSourcePending = ["Open", "Reload", "Apply file review"].includes(state?.busy);
          refreshWorkspaceControls();
          refreshPublicationControls();
        },
      });
    } catch {
      const status = doc.querySelector("#direct-file-status");
      if (status) status.textContent = "Direct file access is unavailable. Open Markdown and Download Markdown remain available.";
    }
  }
  function startDrafts() {
    drafts?.dispose();
    drafts = createDraftControls({
      sourceEditor: sourceChanges, filename: filenameChanges, accessFields: [els.markdown],
      remember: els.rememberDraft, refresh: els.refreshDraft, restore: els.restoreDraft,
      forget: els.forgetDraft, save: els.saveDraft, status: els.draftStatus,
      readDocument: sourceDocument,
      restoreDocument: next => replaceSource(next, "Restored"),
      confirmRestore: next => {
        requireReplacement();
        return win.confirm(`Restore ${next.filename} from browser draft storage and replace the current editor? Download Markdown first to keep the current source. Raw HTML will be turned off and local image access revoked.`);
      },
      confirmForget: name => win.confirm(`Forget the stored draft ${name ?? ""}? This removes only its stored source, keeps the current editor and turns autosave off. Download Markdown first for a separate copy.`),
      openStore, delayMs: draftDelayMs,
    });
  }
  function pauseDrafts() {
    drafts?.dispose();
    drafts = null;
    els.draftStatus.textContent = "Local recovery is paused. Only previously acknowledged commits are stored; this pause does not save current changes.";
  }
  function downloadMarkdown() {
    if (!alive || suspended || composing) return false;
    const captured = raw(), revision = generation, id = ++sourceDownloadId;
    const fresh = () => alive && !suspended && !composing && id === sourceDownloadId
      && revision === generation && unchanged(captured);
    let output = null, link = null, requested = false;
    try {
      const document = markdownDownload({ filename: sourceFilename,
        source: captured.markdown === cleanSource ? originalSource : captured.markdown });
      revokeMarkdown();
      if (!fresh()) return false;
      output = { url: win.URL.createObjectURL(document.blob), revoked: false };
      if (!fresh()) return false;
      sourceDownload = output;
      link = doc.createElement("a");
      link.href = output.url;
      link.download = document.filename;
      doc.body.appendChild(link);
      if (!fresh()) return false;
      link.click();
      requested = true;
      if (fresh()) els.fileStatus.textContent = `Markdown download requested: ${document.filename}.`;
      return true;
    } catch (error) {
      if (fresh()) els.fileStatus.textContent = `${error?.code ?? "SOURCE_DOWNLOAD_ERROR"}: ${error instanceof Error ? error.message : "Markdown download failed."}`;
      return false;
    } finally {
      link?.remove();
      if (output && (!requested || !fresh())) {
        if (sourceDownload === output) sourceDownload = null;
        retireSourceDownload(output);
      }
    }
  }
  listen(els.downloadMarkdown, "click", () => { downloadMarkdown(); });
  async function openMarkdown(file) {
    if (!alive || suspended || composing || !file) return false;
    const accessRevision = sourceAccess.synchronize();
    if (sourceAccess.blocked()) {
      els.fileStatus.textContent = "SOURCE_BUSY: Unlock the active editor before opening Markdown. The current source can still be downloaded.";
      return false;
    }
    directFiles?.changed(); // A newer file-open intent cannot commit an older staged save.
    sourceChanged(); // A later file-open intent supersedes an in-flight restore.
    // The later source selection owns replacement. Retire an earlier image
    // read before capturing fileJob, so its cleanup cannot cancel this open.
    cancelImages();
    retirePublication("File opening started. Prepare a fresh publication after the source is ready.");
    retireWorkspace("File opening started. Prepare the editable workspace again after the source is ready.");
    const job = { raw: raw(), generation, accessRevision };
    fileJob = job; // A newer selection owns publication, even if an old read settles last.
    refreshWorkspaceControls();
    refreshPublicationControls();
    directFiles?.refresh();
    const owns = () => alive && !suspended && fileJob === job;
    const fresh = () => owns() && !composing && sourceAccess.synchronize() === job.accessRevision
      && !sourceAccess.blocked() && generation === job.generation && unchanged(job.raw);
    els.fileStatus.textContent = "Reading local Markdown…";
    try {
      const next = await readMarkdownFile(file);
      if (!fresh()) return false;
      if (job.raw.markdown !== cleanSource && !win.confirm(
        `Replace the current draft with ${next.filename}? Choose Download Markdown first if you need to keep the current source.`,
      )) {
        els.fileStatus.textContent = "Open cancelled; current draft retained.";
        return false;
      }
      if (!fresh()) return false;
      replaceSource(next, "Opened");
      return true;
    } catch (error) {
      if (owns()) els.fileStatus.textContent = `${error?.code ? `${error.code}: ` : ""}${error instanceof Error ? error.message : "The file could not be opened."}`;
      return false;
    } finally {
      if (fileJob === job) {
        if (owns() && !fresh()) els.fileStatus.textContent = "The draft changed during file loading; choose the file again.";
        fileJob = null;
        refreshWorkspaceControls();
        refreshPublicationControls();
        directFiles?.refresh();
      }
    }
  }
  listen(els.openMarkdown, "click", () => {
    sourceAccess.synchronize();
    if (alive && !suspended && !composing && !sourceAccess.blocked()) els.markdownFile.click();
  });
  listen(els.markdownFile, "change", () => {
    const file = els.markdownFile.files?.[0];
    els.markdownFile.value = ""; // A failed/cancelled file can be selected again.
    if (file) void openMarkdown(file);
  });
  listen(els.imageFiles, "change", () => {
    const files = els.imageFiles.files;
    // Admission captures at most 128 entries synchronously before its first
    // await. Do not copy an arbitrarily large FileList just to reject it.
    if (files?.length) void importImages(files);
    els.imageFiles.value = "";
  });
  listen(els.imageFolder, "change", () => {
    cancelImages();
    if (alive && !suspended && directorySupported && els.imageFolder.files?.length)
      els.imageStatus.textContent = "Folder selected. Set the Markdown path within it, then use this image folder. The current grant is unchanged until loading succeeds.";
    refreshImageControls();
  });
  listen(els.imageDocumentPath, "input", () => { cancelImages(); });
  listen(els.imageDocumentPath, "change", () => { cancelImages(); });
  listen(els.applyImageFolder, "click", () => {
    if (directorySupported && els.imageFolder.files?.length)
      void importImages(els.imageFolder.files, { folder: true, documentPath: els.imageDocumentPath.value });
  });
  listen(els.clearImages, "click", clearImages);
  listen(els.cancelImages, "click", cancelImages);
  for (const key of fields) {
    listen(els[key], "input", () => schedulePreview());
    listen(els[key], "change", () => schedulePreview());
  }
  listen(els.markdown, "input", sourceChanged);
  listen(els.markdown, "compositionstart", () => {
    composing = true;
    sourceChanged(); // Fence a recovery read even before the first IME input.
    invalidate();
    status("composing text");
  });
  listen(els.markdown, "compositionend", () => { composing = false; schedulePreview(true); });
  listen(els.render, "click", () => {
    if (jobs.html) { cancel("html"); status("render cancelled"); }
    else void run("html");
  });
  listen(els.downloadPdf, "click", () => {
    if (jobs.pdf) { cancel("pdf"); status("PDF cancelled"); }
    else void run("pdf");
  });
  listen(els.downloadHtml, "click", event => {
    if (!alive || suspended || composing || imageJob || !preparedHtml
      || preparedHtml.generation !== generation || !unchanged(preparedHtml.raw)) {
      event.preventDefault();
      revokeHtml();
    }
  });
  if (publishing) {
    listen(els.prepareEpub, "click", () => { void preparePublication("epub"); });
    listen(els.prepareSvg, "click", () => { void preparePublication("svg"); });
    if (verifyPdfButton) listen(verifyPdfButton, "click", () => { void preparePublication("pdf-verification"); });
    listen(els.cancelPublication, "click", cancelPublication);
    listen(els.downloadPublication, "click", event => {
      if (!publicationOutput || !publicationFresh(publicationOutput.captured)) {
        event.preventDefault();
        retirePublication();
      }
    });
  }
  listen(els.prepareWorkspace, "click", () => { void prepareWorkspace(); });
  listen(els.cancelWorkspace, "click", cancelWorkspace);
  listen(els.downloadWorkspace, "click", event => {
    if (!workspaceOutput || !workspaceFresh(workspaceOutput.captured)) {
      event.preventDefault();
      retireWorkspace();
    }
  });
  listen(win, "pagehide", () => {
    suspended = true;
    composing = false;
    directFiles?.suspend();
    pauseDrafts();
    releaseImages();
    invalidate();
    for (const kind of ["html", "pdf"]) { clients[kind]?.dispose(); clients[kind] = null; }
    els.allowHtml.checked = false;
    status("paused; source retained");
  });
  listen(win, "pageshow", event => {
    if (event.persisted) { suspended = false; directFiles?.resume(); startDrafts(); schedulePreview(true); }
  });
  if (!els.markdown.value) els.markdown.value = sampleMarkdown;
  if (!directorySupported)
    els.imageFolderHelp.textContent = "Folder selection is unavailable in this browser. Select individual images above; only their filenames are authorized.";
  originalSource = cleanSource = els.markdown.value;
  startFiles();
  startDrafts();
  schedulePreview();
  return Object.freeze({
    renderPreview: () => run("html"), downloadPdf: () => run("pdf"), openMarkdown, downloadMarkdown,
    importImages, clearImages, cancelImages,
    prepareWorkspace, cancelWorkspace, verifyPdf: () => preparePublication("pdf-verification"),
    prepareEpub: () => preparePublication("epub"), prepareSvg: () => preparePublication("svg"), cancelPublication,
    get fileAccess() { return directFiles; },
    dispose() {
      if (!alive) return;
      alive = false;
      sourceAccess.dispose();
      directFiles?.dispose();
      pauseDrafts();
      releaseImages();
      invalidate();
      for (const kind of ["html", "pdf"]) { clients[kind]?.dispose(); clients[kind] = null; }
      for (const [target, event, handler] of listeners) target.removeEventListener(event, handler);
      status("demo disposed; source retained");
    },
  });
}

if (typeof document !== "undefined" && typeof window !== "undefined") {
  createDemoController(document, window);
}
