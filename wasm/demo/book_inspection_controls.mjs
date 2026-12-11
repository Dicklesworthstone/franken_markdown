import { bookInspectionOptions, inspectionDownload, readBookInspection } from "../book_inspection.mjs";
import { analysisAuthoringProfileReceipt } from "../render_typography.mjs";
import { bookSmartPunctuationReceipt, parseBookLinkReport, parseBookSourceDiagnosticsReport } from "../book_session.mjs";
import { bookSourceSelections } from "../book_source_diagnostics.mjs";

const fail = (code, message) => Object.assign(new Error(message), { code });
const PAGE_SIZE = 50;

/** Source inspection is explicit and owns its own cancellable worker. It never
 * controls publication, source saves, image grants or the editor's undo history.
 */
export function createBookInspectionControls({ root, controls, collection, worker, urls = URL }) {
  const ids = [
    "inspection-run",
    "inspection-cancel",
    "inspection-chapters",
    "inspection-source",
    "inspection-filter",
    "inspection-findings",
    "inspection-previous",
    "inspection-next",
    "inspection-count",
    "inspection-metrics",
    "inspection-outline",
    "inspection-summary",
    "inspection-status",
    "inspection-save",
    "inspection-download",
  ];
  const el = Object.fromEntries(ids.map((id) => [id, root.querySelector(`#${id}`)]));
  if (Object.values(el).some((value) => !value))
    throw new Error("Missing book inspection controls.");
  let disposed = false,
    suspended = false,
    busy = false,
    generation = 0,
    report = null,
    stamp = null;
  let selected = 0,
    page = 0,
    url = null;
  const listeners = [];
  function alive() {
    if (disposed || suspended) throw fail("INSPECTION_CLOSED", "Inspection is not active.");
  }
  function buttons() {
    const blocked = disposed || suspended || controls.sourceBusy;
    el["inspection-run"].disabled =
      blocked || busy || !collection.files.some((file) => file.role !== "include");
    el["inspection-cancel"].disabled = disposed || suspended || (!busy && !report);
    for (const key of [
      "inspection-chapters",
      "inspection-source",
      "inspection-filter",
      "inspection-save",
    ])
      el[key].disabled = blocked || !report;
    el["inspection-previous"].disabled = blocked || !report || page === 0;
    el["inspection-next"].disabled = blocked || !report || (page + 1) * PAGE_SIZE >= rows().length;
  }
  function revoke() {
    el["inspection-download"].hidden = true;
    el["inspection-download"].removeAttribute("href");
    el["inspection-download"].removeAttribute("download");
    if (url !== null) {
      const old = url;
      url = null;
      urls.revokeObjectURL(old);
    }
  }
  function retire() {
    generation++;
    worker.cancel();
    busy = false;
    report = null;
    stamp = null;
    page = 0;
    revoke();
    for (const key of [
      "inspection-chapters",
      "inspection-findings",
      "inspection-metrics",
      "inspection-outline",
    ])
      el[key].replaceChildren();
    el["inspection-summary"].textContent = "";
    el["inspection-count"].textContent = "";
  }
  function error(error) {
    if (!disposed)
      el["inspection-status"].textContent =
        `${error.code ?? "INSPECTION_ERROR"}: ${error.message ?? "Inspection failed."} Source, saves and publication exports are unchanged.`;
  }
  function current() {
    alive();
    if (!report || stamp !== controls.checkpoint()) {
      retire();
      buttons();
      throw fail("STALE_INSPECTION", "The editor changed. Inspect the current book again.");
    }
    if (controls.sourceBusy)
      throw fail(
        "BOOK_BUSY",
        "Finish importing or composing text before navigating inspection results.",
      );
  }
  function rows() {
    const chapter = report?.chapters[selected];
    if (!chapter) return [];
    const result = [];
    for (const [key, label] of [
      ["statistics", "Structure"],
      ["accessibility", "Accessibility"],
    ]) {
      const check = chapter[key];
      if (check.status === "error")
        result.push({ severity: "failed", label, code: check.code, message: check.message });
      else for (const finding of check.findings) result.push({ ...finding, label });
    }
    const filter = el["inspection-filter"].value;
    return !filter || filter === "all" ? result : result.filter((item) => item.severity === filter);
  }
  function paragraph(parent, text) {
    const p = root.createElement("p");
    p.textContent = text;
    parent.append(p);
  }
  function openSource() {
    current();
    // Inspection indices count published chapters; editor indices also include
    // resources. Bind navigation by the validated chapter identity instead.
    const path = report.chapters[selected].path;
    const index = collection.files.findIndex(
      (file) => file.role !== "include" && file.path === path,
    );
    if (index < 0)
      throw fail("STALE_INSPECTION", "The inspected chapter is no longer in this book.");
    controls.selectSourceRange(index, 0, 0, stamp);
    // Navigating the active chapter changes the host checkpoint, not source.
    stamp = controls.checkpoint();
    el["inspection-status"].textContent =
      `Opened ${report.chapters[selected].path}. Findings have chapter scope; the engine does not provide exact source spans for these checks.`;
  }
  function render() {
    if (!report) {
      buttons();
      return;
    }
    const chapter = report.chapters[selected],
      stats = chapter.statistics;
    el["inspection-metrics"].replaceChildren();
    el["inspection-outline"].replaceChildren();
    if (stats.status === "ok") {
      const m = stats.metrics,
        s = stats.structure;
      paragraph(
        el["inspection-metrics"],
        `${m.words} words; ${m.lines} source lines; ${m.bytes} UTF-8 bytes. Estimated reading ${m.reading_time_secs} seconds; speaking ${m.speaking_time_secs} seconds.`,
      );
      paragraph(
        el["inspection-metrics"],
        `Readability estimate: ${m.reading_ease_label}; Flesch ${m.flesch_reading_ease}; grade ${m.flesch_kincaid_grade}. Heuristics, not language-independent quality scores.`,
      );
      paragraph(
        el["inspection-metrics"],
        `${s.headings_total} headings; ${s.paragraphs} paragraphs; ${s.tables} tables; ${s.code_blocks} code blocks; ${s.images} images; ${s.links_total} links; ${s.task_items_completed}/${s.task_items_total} completed tasks.`,
      );
      // Never invent a source span by searching for a heading's displayed text.
      const outline = root.createElement("pre");
      outline.textContent =
        stats.outline
          .slice(0, 200)
          .map((h) => `${"  ".repeat(h.level - 1)}${h.text}`)
          .join("\n") || "No headings reported.";
      el["inspection-outline"].append(outline);
      if (stats.outline.length > 200)
        paragraph(
          el["inspection-outline"],
          `Showing 200 of ${stats.outline.length} headings. The downloaded report includes the full admitted outline.`,
        );
    } else
      paragraph(
        el["inspection-metrics"],
        "Statistics did not complete for this chapter. No zero-valued substitute is shown.",
      );
    const findings = rows();
    page = Math.min(page, Math.max(0, Math.ceil(findings.length / PAGE_SIZE) - 1));
    el["inspection-findings"].replaceChildren();
    for (const item of findings.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE)) {
      const row = root.createElement("li");
      const label = root.createElement("p");
      label.textContent = `${item.label} / ${item.severity} / ${item.code}: ${item.message}`;
      const button = root.createElement("button");
      button.type = "button";
      button.textContent = "Open chapter source";
      button.addEventListener("click", () => invoke(openSource));
      row.append(label, button);
      el["inspection-findings"].append(row);
    }
    el["inspection-count"].textContent = findings.length
      ? `${page * PAGE_SIZE + 1}–${Math.min((page + 1) * PAGE_SIZE, findings.length)} of ${findings.length} matching items in ${chapter.path}.`
      : "No items match this filter. Check the whole-book summary for failed checks and other chapters.";
    buttons();
  }
  function overview() {
    const s = report.summary;
    const verdict =
      s.verdict === "incomplete"
        ? "INCOMPLETE"
        : s.verdict === "findings"
          ? "FINDINGS TO REVIEW"
          : "NO FINDINGS FROM THESE CHECKS";
    el["inspection-summary"].textContent =
      `${verdict}. ${s.failedChecks} failed checks; ${s.findings.error} errors, ${s.findings.warning} warnings, ${s.findings.info} informational findings. Statistics cover ${s.analyzedChapters}/${s.totalChapters} source chapters: ${s.total.words} words; estimated reading ${s.total.reading_time_secs} seconds. This is not a publication-conformance verdict.`;
    el["inspection-chapters"].replaceChildren(
      ...report.chapters.map((chapter, i) => {
        const option = root.createElement("option");
        option.value = String(i);
        const count = [chapter.statistics, chapter.accessibility].reduce(
          (n, c) => n + (c.status === "ok" ? c.findings.length : 1),
          0,
        );
        option.textContent = `${i + 1}. ${chapter.path} (${count} findings/failed checks)`;
        return option;
      }),
    );
    selected = Math.min(selected, report.chapters.length - 1);
    el["inspection-chapters"].value = String(selected);
    render();
  }
  async function run() {
    let ticket = null;
    try {
      alive();
      if (controls.sourceBusy)
        throw fail("BOOK_BUSY", "Finish importing or composing text before inspection.");
      retire();
      const project = controls.captureProject(),
        captured = controls.checkpoint();
      const files = project.files.filter((file) => file.role !== "include")
        .map(({ path, source }) => ({ path, source }));
      // This panel inspects original source, not the typographic publication.
      // Select only the grammar without reading publication/resource getters;
      // retain descriptor admission for a malformed accessor-valued profile.
      const profile = Object.getOwnPropertyDescriptor(project.options ?? {}, "profile");
      const sourceOptions = {};
      if (profile) Object.defineProperty(sourceOptions, "profile", profile);
      const analysis = bookInspectionOptions(sourceOptions);
      if (!files.length)
        throw fail("EMPTY_BOOK", "Add a published chapter before running chapter inspection.");
      ticket = ++generation;
      busy = true;
      buttons();
      el["inspection-status"].textContent =
        "Running Rust source-structure and accessibility checks in a separate worker. Cancel remains available; no export is being created.";
      // Only the captured source dialect crosses this source-only route.
      // Image/font grants, include expansion and PDF layout remain excluded.
      const result = await worker.render(files, "inspection",
        analysis.profile === undefined ? undefined : analysis);
      const fence = () => {
        if (disposed || suspended || ticket !== generation || captured !== controls.checkpoint())
          throw fail("STALE_INSPECTION", "The book changed while inspection was running.");
      };
      fence();
      if (result.format !== "book-inspection")
        throw fail("INVALID_INSPECTION", "The worker returned a different result type.");
      analysisAuthoringProfileReceipt(result, analysis.profile, "INVALID_INSPECTION");
      const checked = await readBookInspection(result.bytes, files, analysis);
      fence();
      report = checked;
      stamp = captured;
      busy = false;
      page = 0;
      overview();
      el["inspection-status"].textContent =
        "Inspection finished. Review each chapter and any failed checks. Source findings do not validate transclusion-expanded book links, authorized images, or final PDF/EPUB conformance.";
      return structuredClone(report);
    } catch (e) {
      if (!disposed && (ticket === null || ticket === generation)) {
        retire();
        error(e);
        buttons();
      }
      throw e;
    } finally {
      if (!disposed && ticket === generation) {
        busy = false;
        buttons();
      }
    }
  }
  function changed() {
    if (disposed) return;
    retire();
    buttons();
    el["inspection-status"].textContent =
      "Book or editor state changed. The previous report and its download were retired; run inspection again.";
  }
  function invoke(fn) {
    try {
      fn();
    } catch (e) {
      error(e);
    }
  }
  function on(element, type, listener) {
    element.addEventListener(type, listener);
    listeners.push(() => element.removeEventListener(type, listener));
  }
  const unsubscribe = collection.subscribe(changed);
  const unsubscribeState = controls.subscribeSourceState(() => {
    if (controls.sourceBusy) changed();
    else buttons();
  });
  for (const id of [
    "source-role",
    "chapter-source",
    "chapter-path",
    "chapters",
    "title",
    "author",
    "lang",
    "font",
    "dark-mode",
    "font-scale",
    "toc",
    "page-numbers",
  ]) {
    const input = root.querySelector(`#${id}`);
    on(input, "input", changed);
    on(input, "change", changed);
  }
  on(el["inspection-run"], "click", () => {
    void run().catch(() => {});
  });
  on(el["inspection-cancel"], "click", () => {
    retire();
    buttons();
    el["inspection-status"].textContent =
      "Inspection cancelled and cleared. Source and publication exports are unchanged.";
  });
  on(el["inspection-source"], "click", () => invoke(openSource));
  on(el["inspection-chapters"], "change", () =>
    invoke(() => {
      current();
      const next = Number(el["inspection-chapters"].value);
      if (!Number.isInteger(next) || next < 0 || next >= report.chapters.length)
        throw fail("INVALID_SELECTION", "Choose an inspected chapter.");
      selected = next;
      page = 0;
      render();
    }),
  );
  on(el["inspection-filter"], "change", () =>
    invoke(() => {
      current();
      page = 0;
      render();
    }),
  );
  on(el["inspection-previous"], "click", () =>
    invoke(() => {
      current();
      page = Math.max(0, page - 1);
      render();
    }),
  );
  on(el["inspection-next"], "click", () =>
    invoke(() => {
      current();
      page++;
      render();
    }),
  );
  on(el["inspection-save"], "click", () =>
    invoke(() => {
      current();
      revoke();
      url = urls.createObjectURL(inspectionDownload(report));
      el["inspection-download"].href = url;
      el["inspection-download"].download = "book-inspection.json";
      el["inspection-download"].hidden = false;
      el["inspection-status"].textContent =
        "Report prepared. Click Download inspection report to save it. It contains filenames, source fingerprints, headings and findings; review it before sharing.";
    }),
  );
  on(el["inspection-download"], "click", (event) => {
    try {
      current();
      if (!url) throw fail("STALE_INSPECTION", "Prepare the report again.");
    } catch (e) {
      event.preventDefault();
      error(e);
    }
  });
  retire();
  buttons();
  return Object.freeze({
    run,
    suspend() {
      if (disposed) return;
      suspended = true;
      retire();
      buttons();
    },
    resume() {
      if (disposed) return;
      suspended = false;
      buttons();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      retire();
      unsubscribe();
      unsubscribeState();
      for (const remove of listeners) remove();
      worker.dispose();
    },
  });
}

/** Add the optional inspection surface without replacing the publisher's
 * existing document, import, search, preview or export controls. All UI strings
 * are static; source-derived values are subsequently assigned as text only. */
export function createBookInspectionPanel(root) {
  if (root.querySelector("#inspection-panel")) throw new Error("Inspection panel already exists.");
  function node(tag, attributes, ...children) {
    const element = root.createElement(tag);
    for (const [key, value] of Object.entries(attributes ?? {})) element.setAttribute(key, value);
    for (const child of children)
      element.append(typeof child === "string" ? root.createTextNode(child) : child);
    return element;
  }
  const button = (id, label, disabled = true) =>
    node("button", { id, type: "button", ...(disabled ? { disabled: "" } : {}) }, label);
  const select = node(
    "select",
    { id: "inspection-filter", disabled: "" },
    ...[
      ["all", "All findings and failed checks"],
      ["error", "Source errors"],
      ["warning", "Warnings"],
      ["info", "Information"],
      ["failed", "Failed checks"],
    ].map(([value, label]) => node("option", { value }, label)),
  );
  const panel = node(
    "section",
    { id: "inspection-panel", "aria-labelledby": "inspection-title" },
    node("h2", { id: "inspection-title" }, "Inspect source quality and accessibility"),
    node(
      "p",
      { id: "inspection-help" },
      "Run the Rust engine’s structural analysis and authoring-time accessibility checks on every original published chapter. Include-only sources are excluded from these chapter-scoped checks. This does not validate transclusion-expanded book links, image grants, or final publication conformance. Checks are manual and do not block exporting.",
    ),
    node(
      "p",
      {},
      button("inspection-run", "Inspect all source chapters", false),
      button("inspection-cancel", "Cancel and clear inspection"),
    ),
    node(
      "p",
      { id: "inspection-status", role: "status" },
      "Add chapters, then run inspection before publishing. Source is never uploaded.",
    ),
    node("p", { id: "inspection-summary", "aria-live": "polite" }),
    node("label", { for: "inspection-chapters" }, "Inspected chapter"),
    node("select", {
      id: "inspection-chapters",
      disabled: "",
      "aria-describedby": "inspection-help",
    }),
    node("p", {}, button("inspection-source", "Open this chapter’s source")),
    node("div", { id: "inspection-metrics" }),
    node(
      "details",
      {},
      node("summary", {}, "Source chapter outline"),
      node("div", { id: "inspection-outline" }),
    ),
    node("label", { for: "inspection-filter" }, "Finding filter"),
    select,
    node("p", { id: "inspection-count" }),
    node("ul", { id: "inspection-findings" }),
    node(
      "p",
      {},
      button("inspection-previous", "Previous 50 items"),
      button("inspection-next", "Next 50 items"),
    ),
    node("p", {}, button("inspection-save", "Prepare inspection report")),
    node(
      "p",
      {},
      node("a", { id: "inspection-download", hidden: "" }, "Download inspection report"),
    ),
    node(
      "p",
      {},
      "Reports contain filenames, fingerprints, headings and finding text. Review them before sharing. Edits retire reports and downloads. Exact finding spans are unavailable; navigation opens the source chapter. ",
      node("a", { href: "../INSPECTION.md" }, "Inspection scope and limits"),
    ),
  );
  const publish = root.querySelector('[aria-labelledby="publish-title"]');
  if (publish) publish.before(panel);
  else root.body.append(panel);
  return panel;
}

/** Expanded navigation preflight. Independent from source lint and publication:
 * one dedicated worker, explicit runs, no asset grants, no automatic repairs. */
export function createBookLinkControls(options) {
  return createBookCheckControls(options, false);
}

/** Parser warnings from the actual expanded chapters, including bounded literal
 * fallbacks. This has its own worker and source-ownership fence. */
export function createBookSourceDiagnosticsControls(options) {
  return createBookCheckControls(options, true);
}

function createBookCheckControls({ root, controls, collection, worker, urls = URL }, parser) {
  const ids = [
    "links-run",
    "links-cancel",
    "links-summary",
    "links-status",
    "links-findings",
    "links-count",
    "links-previous",
    "links-next",
    "links-save",
    "links-download",
  ];
  const el = Object.fromEntries(ids.map((id) => [id, root.querySelector(`#${parser ? id.replace(/^links-/, "parser-") : id}`)]));
  if (Object.values(el).some((value) => !value)) throw new Error("Missing book check controls.");
  let disposed = false,
    suspended = false,
    busy = false,
    generation = 0;
  let report = null,
    stamp = null,
    rows = [],
    page = 0,
    url = null;
  let sourceSelections = new Map();
  const listeners = [];
  function alive() {
    if (disposed || suspended) throw fail(parser ? "SOURCE_DIAGNOSTICS_CLOSED" : "LINK_CHECK_CLOSED", "Book checking is not active.");
  }
  function buttons() {
    const blocked = disposed || suspended || controls.sourceBusy;
    el["links-run"].disabled =
      blocked || busy || !collection.files.some((file) => file.role !== "include");
    el["links-cancel"].disabled = disposed || suspended || (!busy && !report);
    el["links-save"].disabled = blocked || !report;
    el["links-previous"].disabled = blocked || !report || page === 0;
    el["links-next"].disabled = blocked || !report || (page + 1) * PAGE_SIZE >= rows.length;
  }
  function revoke() {
    el["links-download"].hidden = true;
    el["links-download"].removeAttribute("href");
    el["links-download"].removeAttribute("download");
    if (url !== null) {
      const previous = url;
      url = null;
      urls.revokeObjectURL(previous);
    }
  }
  function retire() {
    generation++;
    worker.cancel();
    busy = false;
    report = null;
    stamp = null;
    rows = [];
    sourceSelections = new Map();
    page = 0;
    revoke();
    el["links-findings"].replaceChildren();
    el["links-summary"].textContent = "";
    el["links-count"].textContent = "";
  }
  function error(value) {
    if (!disposed)
      el["links-status"].textContent =
        `${value?.code ?? "LINK_CHECK_FAILED"}: ${value?.message ?? "Link checking failed."} No clean result was issued. Source and publication exports are unchanged.`;
  }
  function current() {
    alive();
    if (!report || stamp !== controls.checkpoint()) {
      retire();
      buttons();
      throw fail(
        parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK",
        "Source or editor state changed. Check the current book again.",
      );
    }
    if (controls.sourceBusy)
      throw fail("BOOK_BUSY", "Finish importing or composing text before using link results.");
  }
  function open(path) {
    current();
    if (!report.chapters.some((chapter) => chapter.path === path))
      throw fail("INVALID_SELECTION", "Choose a reported chapter.");
    const index = collection.files.findIndex(
      (file) => file.role !== "include" && file.path === path,
    );
    if (index < 0)
      throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "The publishing chapter is no longer in this book.");
    navigate(index, 0, 0);
    el["links-status"].textContent = parser
      ? `Opened ${path}. Diagnostic byte ranges describe the expanded chapter and can include transcluded text. No original include range is selected.`
      : report.chapters.find(chapter => chapter.path === path).findings.some(finding => finding.source?.status === "mapped")
        ? `Opened ${path}. Use a finding's source controls to select its original destination or enclosing block, including shared include files.`
        : `Opened ${path}. The destination occurs in this expanded chapter and may come from an include. No exact original-source span is available; no automatic edit was made.`;
  }
  function navigate(index, start, end) {
    const snapshot = report, ticket = generation;
    const receipt = controls.selectSourceRange(index, start, end, stamp);
    if (!snapshot || report !== snapshot || ticket !== generation || controls.sourceBusy
        || receipt === undefined || receipt !== controls.checkpoint())
      throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK",
        "The editor or report changed during source navigation. Check the current book again.");
    stamp = receipt;
  }
  function openSource(finding, rangeIndex = 0) {
    current();
    if (!rows.some(row => row.finding === finding)
        || finding.source?.status !== "mapped" || !Number.isInteger(rangeIndex))
      throw fail("INVALID_SELECTION", "Choose a reported original-source range.");
    const range = finding.source.ranges[rangeIndex], selection = sourceSelections.get(range);
    const index = selection ? collection.files.findIndex(file => file.path === selection.path) : -1;
    if (index < 0 || collection.files[index].source !== selection.source)
      throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "The original source changed. Check the current book again.");
    navigate(index, selection.start, selection.end);
    el["links-status"].textContent = range.kind === "generated"
      ? `Opened the source boundary in ${range.path} where include expansion inserted a separator.`
      : !parser && finding.source.precision === "block"
        ? `Selected an original source fragment of the enclosing syntax block in ${range.path}. Review this block to locate the reported destination; no exact destination token was proven.`
      : range.kind === "rewritten"
        ? `Selected the original URL token in ${range.path}. Its published spelling was rewritten during include expansion.`
        : parser ? `Selected original source in ${range.path}. The expanded diagnostic range remains in the report.`
          : `Selected the original destination source in ${range.path}. Reference-style links may select the shared reference definition.`;
  }
  function invoke(fn) {
    try {
      fn();
    } catch (value) {
      error(value);
    }
  }
  function show() {
    el["links-findings"].replaceChildren();
    if (!report) {
      buttons();
      return;
    }
    for (const { path, finding } of rows.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE)) {
      const row = root.createElement("li"),
        label = root.createElement("p");
      label.textContent = `${path} — ${finding.code}: ${finding.message}`;
      const destination = root.createElement("pre");
      destination.textContent = parser ? `Expanded chapter UTF-8 bytes ${finding.start}–${finding.end}.` : finding.destination;
      // Never turn a reported destination into a clickable URL or parsed HTML.
      const button = root.createElement("button");
      button.type = "button";
      button.textContent = "Open publishing chapter";
      const snapshot = report;
      button.addEventListener("click", () =>
        invoke(() => {
          if (report !== snapshot)
            throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "This result belongs to an older check.");
          open(path);
        }),
      );
      row.append(label, destination, button);
      if (finding.source?.status === "mapped") {
        finding.source.ranges.forEach((range, index) => {
          const sourceButton = root.createElement("button");
          sourceButton.type = "button";
          const action = range.kind === "generated" ? "Open boundary" : parser ? "Select source"
            : finding.source.precision === "destination" ? "Select destination source" : "Select enclosing block source";
          sourceButton.textContent = `${action}: ${range.path} (${range.start}–${range.end} UTF-8 bytes${range.kind === "rewritten" ? "; original URL token" : ""})`;
          sourceButton.addEventListener("click", () => invoke(() => {
            if (report !== snapshot) throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "This result belongs to an older check.");
            openSource(finding, index);
          }));
          row.append(sourceButton);
        });
      } else {
        const unavailable = root.createElement("p");
        unavailable.textContent = finding.source
          ? `Original-source navigation is unavailable (${finding.source.reason}). ${parser ? "The expanded range is still valid." : "Open the publishing chapter to review the finding."}`
          : "This WASM package does not provide original-source locations. Rebuild the matching package to select chapter and include-file ranges.";
        row.append(unavailable);
      }
      el["links-findings"].append(row);
    }
    el["links-count"].textContent = rows.length
      ? `${page * PAGE_SIZE + 1}–${Math.min((page + 1) * PAGE_SIZE, rows.length)} of ${rows.length} ${parser ? "parser" : "navigation"} findings.`
      : parser ? "No parser warnings were reported for these expanded chapters."
        : "No broken local chapter or anchor references were reported by this check.";
    const s = report.summary;
    el["links-summary"].textContent = parser
      ? `${s.diagnostics} parser diagnostics in ${s.chapters} expanded chapters. Expanded byte ranges are retained. Select source opens verified original chapter/include ranges when available; separate buttons preserve findings that cross source files.`
      : `${s.findings} findings in ${s.chapters} expanded chapters; ${s.checked} local link and footnote-reference checks. ${s.external} external URLs and ${s.unchecked} other local resources were NOT verified. Images, raw HTML IDs, and PDF/EPUB conformance are outside this check.`;
    buttons();
  }
  async function run() {
    let ticket = null;
    try {
      alive();
      if (controls.sourceBusy)
        throw fail("BOOK_BUSY", "Finish importing or composing text before checking the book.");
      retire();
      const project = controls.captureProject(),
        captured = controls.checkpoint();
      const files = [],
        includeSources = [];
      for (const file of project.files) {
        (file.role === "include" ? includeSources : files).push({
          path: file.path,
          source: file.source,
        });
      }
      if (!files.length)
        throw fail("EMPTY_BOOK", "Add a published chapter before checking the book.");
      ticket = ++generation;
      busy = true;
      buttons();
      el["links-status"].textContent = parser
        ? "Expanding selected sources and collecting parser diagnostics in a separate worker. No images, fonts or URLs are loaded."
        : "Expanding selected sources and checking local chapter navigation in a separate worker. No images, fonts or URLs are loaded.";
      const profile = project.options?.profile;
      const smartPunctuation = project.options?.smartPunctuation;
      const result = await worker.render(files, parser ? "diagnostics" : "links", {
        ...(profile === undefined ? {} : { profile }),
        ...(smartPunctuation === undefined ? {} : { smartPunctuation }),
        includeSources,
      });
      if (disposed || suspended || ticket !== generation || captured !== controls.checkpoint()) {
        throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "The book changed while it was being checked.");
      }
      if (result.format !== (parser ? "book-diagnostics" : "book-links"))
        throw fail(parser ? "INVALID_BOOK_SOURCE_DIAGNOSTICS" : "INVALID_LINK_REPORT", "The worker returned a different result type.");
      bookSmartPunctuationReceipt(result, smartPunctuation);
      report = (parser ? parseBookSourceDiagnosticsReport : parseBookLinkReport)(
        result.bytes,
        files.map((file) => file.path),
      );
      sourceSelections = bookSourceSelections(report, project.files, parser ? "diagnostics" : "findings",
        () => fail(parser ? "INVALID_BOOK_SOURCE_DIAGNOSTICS" : "INVALID_LINK_REPORT",
          "The report's original-source ranges do not match the captured book."));
      stamp = captured;
      busy = false;
      rows = report.chapters.flatMap((chapter) =>
        (parser ? chapter.diagnostics : chapter.findings).map((finding) => ({ path: chapter.path, finding })),
      );
      page = 0;
      show();
      el["links-status"].textContent = parser
        ? "Parser checking finished. Review warnings before publishing, especially limits that preserve content as literal text. Findings include selected transclusions."
        : "Link checking finished. Review the findings and unchecked categories before publishing. This is not a final-format conformance verdict.";
      return report;
    } catch (value) {
      if (!disposed && (ticket === null || ticket === generation)) {
        retire();
        error(value);
        buttons();
      }
      throw value;
    } finally {
      if (!disposed && ticket === generation) {
        busy = false;
        buttons();
      }
    }
  }
  function changed() {
    if (disposed) return;
    retire();
    buttons();
    el["links-status"].textContent = parser
      ? "Book or editor state changed. The previous parser check and its download were retired."
      : "Book or editor state changed. The previous link check and its download were retired.";
  }
  function save() {
    current();
    revoke();
    const blob = new Blob([JSON.stringify(report) + "\n"], { type: "application/json" });
    url = urls.createObjectURL(blob);
    el["links-download"].href = url;
    el["links-download"].download = parser ? "book-source-diagnostics.json" : "book-links.json";
    el["links-download"].hidden = false;
    el["links-status"].textContent = parser
      ? "Report prepared. Click Download parser report to save the diagnostics, expanded byte ranges and available original-source locations."
      : "Report prepared. Click Download link report to save it. It contains chapter names, destinations and available original-source locations, which may be sensitive; review it before sharing.";
  }
  function on(element, type, handler) {
    element.addEventListener(type, handler);
    listeners.push(() => element.removeEventListener(type, handler));
  }
  const unsubscribe = collection.subscribe(changed);
  const unsubscribeState = controls.subscribeSourceState(() => {
    if (controls.sourceBusy) changed();
    else buttons();
  });
  for (const id of [
    "source-role",
    "chapter-source",
    "chapter-path",
    "chapters",
    "title",
    "author",
    "lang",
    "font",
    "dark-mode",
    "font-scale",
    "toc",
    "page-numbers",
  ]) {
    const element = root.querySelector(`#${id}`);
    if (element) {
      on(element, "input", changed);
      on(element, "change", changed);
    }
  }
  on(el["links-run"], "click", () => {
    void run().catch(() => {});
  });
  on(el["links-cancel"], "click", () => {
    retire();
    buttons();
    el["links-status"].textContent = parser
      ? "Parser check cancelled and cleared. Source and publication exports are unchanged."
      : "Link check cancelled and cleared. Source and publication exports are unchanged.";
  });
  for (const [id, delta] of [
    ["links-previous", -1],
    ["links-next", 1],
  ])
    on(el[id], "click", () =>
      invoke(() => {
        current();
        const next = page + delta;
        if (next >= 0 && next * PAGE_SIZE < rows.length) {
          page = next;
          show();
        }
      }),
    );
  on(el["links-save"], "click", () => invoke(save));
  on(el["links-download"], "click", (event) => {
    try {
      current();
      if (!url) throw fail(parser ? "STALE_SOURCE_DIAGNOSTICS" : "STALE_LINK_CHECK", "Prepare the report again.");
    } catch (value) {
      event.preventDefault();
      error(value);
    }
  });
  retire();
  buttons();
  return Object.freeze({
    run,
    open,
    openSource,
    save,
    suspend() {
      if (disposed) return;
      suspended = true;
      retire();
      buttons();
    },
    resume() {
      if (disposed) return;
      suspended = false;
      buttons();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      retire();
      unsubscribe();
      unsubscribeState();
      for (const remove of listeners) remove();
      worker.dispose();
    },
  });
}

/** A separate preflight surface; does not replace or gate publication or lint. */
export function createBookLinkPanel(root) {
  return createBookCheckPanel(root, false);
}

export function createBookSourceDiagnosticsPanel(root) {
  return createBookCheckPanel(root, true);
}

function createBookCheckPanel(root, parser) {
  if (root.querySelector(parser ? "#parser-panel" : "#links-panel")) throw new Error("Book link panel already exists.");
  function node(tag, attributes, ...children) {
    const element = root.createElement(tag);
    for (const [key, value] of Object.entries(attributes ?? {}))
      element.setAttribute(key, parser && ["id", "aria-labelledby"].includes(key)
        ? value.replace(/^links-/, "parser-") : value);
    for (const child of children)
      element.append(typeof child === "string" ? root.createTextNode(child) : child);
    return element;
  }
  const button = (id, label, disabled = true) =>
    node("button", { id, type: "button", ...(disabled ? { disabled: "" } : {}) }, label);
  const panel = node(
    "section",
    { id: "links-panel", "aria-labelledby": "links-title" },
    node("h2", { id: "links-title" }, parser ? "Check expanded chapter parsing" : "Check expanded book links"),
    node(
      "p",
      {},
      parser
        ? "Find parser work/depth limits, unclosed fences and malformed references in the chapters that will be published, after include expansion. The renderer retains literal text when a parser limit is reached; these warnings show where to review it."
        : "Check local chapter links and heading/footnote anchors after Rust expands the selected include sources. Missing includes, cycles, and budget failures stop the check rather than producing a partial clean report. No network requests or asset loading occur.",
    ),
    node(
      "p",
      {},
      button("links-run", parser ? "Check expanded chapter parsing" : "Check expanded book links", false),
      button("links-cancel", parser ? "Cancel and clear parser check" : "Cancel and clear link check"),
    ),
    node(
      "p",
      { id: "links-status", role: "status" },
      "Run this check before publishing. It does not change your source or create an export.",
    ),
    node("p", { id: "links-summary", "aria-live": "polite" }),
    node("p", { id: "links-count" }),
    node("ol", { id: "links-findings" }),
    node(
      "p",
      {},
      button("links-previous", "Previous 50 findings"),
      button("links-next", "Next 50 findings"),
    ),
    node("p", {}, button("links-save", parser ? "Prepare parser report" : "Prepare link report")),
    node("p", {}, node("a", { id: "links-download", hidden: "" }, parser ? "Download parser report" : "Download link report")),
    node(
      "p",
      {},
      parser
        ? "Expanded ranges are UTF-8 bytes in the published chapter. Separate source ranges identify original selected chapters and include files; rewritten URL tokens and generated boundaries are labeled. Unavailable mappings never become guessed editor offsets. These checks do not validate links, images or final PDF/EPUB conformance."
        : "Scope: safe HTML navigation from the expanded AST. Original-source controls select parser-proven destination tokens or explicitly labeled enclosing blocks, including shared include files. Unavailable mappings never become guessed editor offsets. External URLs, downloads, images, raw HTML IDs, and final PDF/EPUB conformance are not verified. Report destinations may contain sensitive information.",
    ),
  );
  const publish = root.querySelector('[aria-labelledby="publish-title"]');
  if (publish) publish.before(panel);
  else root.body.append(panel);
  return panel;
}
