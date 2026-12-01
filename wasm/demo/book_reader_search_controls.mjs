import { createBookSearchEngine } from "../book_search_engine.mjs";
import { admittedBookSearchIndex, parseBookSearchIndex } from "../book_search_index.mjs";

const failure = (code, message) => Object.assign(new Error(message), { code });

/** Reader-visible book search over the native expanded index. One disposable
 * worker builds the index; repeated queries reuse one current immutable capture.
 * No source edits, image/font reads, remote requests or HTML insertion occur.
 */
export function createBookReaderSearchControls({
  root, controls, collection, worker, onNavigate, engine = createBookSearchEngine(),
}) {
  if (typeof onNavigate !== "function") throw new TypeError("Book search needs an owned preview navigation callback.");
  const ids = ["reader-search-panel", "reader-search-query", "reader-search-run", "reader-search-cancel",
    "reader-search-results", "reader-search-previous", "reader-search-next", "reader-search-status"];
  const el = Object.fromEntries(ids.map(id => [id, root.querySelector("#" + id)]));
  if (Object.values(el).some(value => !value)) throw new Error("Missing rendered-book search controls.");
  let disposed = false, suspended = false, sourceComposing = false, queryComposing = false;
  let sourceEpoch = 0, queryEpoch = 0, navigationEpoch = 0, capturing = false;
  let owner = null, rows = null, answer = null, answerQuery = "", page = 0;
  let flight = null, searching = false, opening = false, settled = Promise.resolve();
  let resultButtons = [];
  const listeners = [];
  const blocked = () => disposed || suspended || sourceComposing || queryComposing || controls.sourceBusy;
  const changedOwner = expected => disposed || suspended || !expected || expected.epoch !== sourceEpoch
    || expected.revision !== collection.revision || expected.resource !== collection.renderResourceRevision
    || expected.configuration !== collection.renderConfigurationRevision;
  const current = expected => {
    if (changedOwner(expected) || controls.sourceBusy || sourceComposing
        || expected.checkpoint !== controls.checkpoint())
      throw failure("STALE_SOURCE", "The book or editor changed. Search the current book again.");
  };
  function buttons() {
    const unavailable = blocked();
    el["reader-search-run"].disabled = unavailable || (flight !== null
      && (searching || changedOwner(flight.owner)));
    el["reader-search-cancel"].disabled = disposed || suspended || (!flight && !searching && !rows && !answer && !opening);
    el["reader-search-previous"].disabled = unavailable || searching || !answer || page === 0;
    el["reader-search-next"].disabled = unavailable || searching || !answer
      || (page + 1) * engine.LIMITS.page >= answer.results.length;
    for (const button of resultButtons) button.disabled = unavailable || searching || opening;
  }
  function clearResults() {
    answer = null; answerQuery = ""; page = 0; resultButtons = [];
    el["reader-search-results"].replaceChildren();
  }
  function invalidate(message = "The book changed. Search again to review current rendered text.") {
    sourceEpoch++; queryEpoch++; navigationEpoch++;
    rows = owner = null; searching = opening = false;
    clearResults();
    // Keep the physical slot until the worker promise settles, even if a custom
    // host's cancel() revokes authority without synchronously completing I/O.
    worker.cancel();
    if (!disposed) el["reader-search-status"].textContent = message;
    buttons();
  }
  const report = error => {
    if (!disposed) el["reader-search-status"].textContent =
      `${error?.code ?? "BOOK_SEARCH_FAILED"}: ${error?.message ?? "Search failed."} Source is unchanged.`;
  };
  function admitted() {
    if (disposed || suspended) throw failure("SEARCH_CLOSED", "Rendered-book search is not active.");
    if (sourceComposing || queryComposing || controls.sourceBusy)
      throw failure("BOOK_BUSY", "Finish importing or composing text before searching.");
  }
  async function ensureRows(submitted) {
    admitted();
    if (rows) { current(owner); return rows; }
    if (flight) throw failure("BOOK_BUSY", "Wait for the current book index or cancel it.");
    // captureProject commits the current editor and validates pending settings;
    // its source-only result contains no resource bytes or restored permissions.
    let project;
    capturing = true;
    try { project = controls.captureProject(); }
    finally { capturing = false; }
    admitted();
    if (!project || !Array.isArray(project.files))
      throw failure("INVALID_PROJECT", "The source host did not provide a book project.");
    const expected = { epoch: sourceEpoch, revision: collection.revision,
      resource: collection.renderResourceRevision, configuration: collection.renderConfigurationRevision,
      checkpoint: controls.checkpoint() };
    const files = [], includeSources = [];
    for (const file of project.files) {
      if (!file || (file.role !== undefined && file.role !== "chapter" && file.role !== "include"))
        throw failure("INVALID_PROJECT", "Book sources have an invalid publication role.");
      (file.role === "include" ? includeSources : files).push({ path: file.path, source: file.source });
    }
    const paths = files.map(file => file.path);
    const options = { profile: project.options?.profile, expandIncludes: project.options?.expandIncludes, includeSources };
    current(expected);
    const task = { owner: expected, submitted, promise: null };
    flight = task;
    el["reader-search-status"].textContent = "Indexing book text…";
    buttons();
    task.promise = Promise.resolve().then(() => {
      current(expected);
      return worker.render(files, "search-index", options);
    }).then(async output => {
      current(expected);
      if (flight !== task || output?.format !== "book-search-index")
        throw failure("INVALID_BOOK_SEARCH_INDEX", "The worker returned a different book-search operation.");
      const index = admittedBookSearchIndex(output.index, paths) ?? parseBookSearchIndex(output.bytes, paths);
      // Row preparation also yields. Silent DOM edits are checked before final
      // publication; ordinary edits/ownership changes cancel every work slice.
      const prepared = await engine.prepareAsync(index, { cancelled: () => changedOwner(expected) });
      current(expected);
      if (!prepared || flight !== task)
        throw failure("STALE_SOURCE", "This index no longer belongs to the current book.");
      rows = prepared; owner = expected;
      return rows;
    }).finally(() => {
      if (flight === task) flight = null;
      if (!disposed) buttons();
    });
    return task.promise;
  }
  async function open(result, capturedAnswer, token, expected) {
    if (opening) return;
    const check = () => {
      admitted(); current(expected);
      if (answer !== capturedAnswer || queryEpoch !== token || el["reader-search-query"].value !== answerQuery
          || !capturedAnswer.results.includes(result))
        throw failure("STALE_SEARCH", "The selected result belongs to an earlier search.");
    };
    const navigation = ++navigationEpoch;
    try {
      check(); opening = true; buttons();
      await onNavigate({ source: result.row.source, path: result.row.page, fragment: result.row.anchor },
        expected.checkpoint, check);
      check();
      if (navigation === navigationEpoch)
        el["reader-search-status"].textContent = "Opened the matching chapter section.";
    } catch (error) {
      if (!disposed && navigation === navigationEpoch && answer === capturedAnswer) report(error);
    } finally {
      if (navigation === navigationEpoch) opening = false;
      if (!disposed) buttons();
    }
  }
  function show() {
    admitted(); current(owner);
    if (!answer || answerQuery !== el["reader-search-query"].value)
      throw failure("STALE_SEARCH", "Search the current query before selecting results.");
    const capturedAnswer = answer, expected = owner, token = queryEpoch;
    const start = page * engine.LIMITS.page;
    resultButtons = [];
    el["reader-search-results"].replaceChildren();
    for (const result of answer.results.slice(start, start + engine.LIMITS.page)) {
      const item = root.createElement("li"), button = root.createElement("button");
      const detail = root.createElement("p"), source = root.createElement("p");
      button.type = "button";
      button.textContent = engine.excerpt(result.row.title, [], result.titleOffset)
        + (result.row.anchor ? " — " + engine.excerpt(result.row.anchor, [], 0) : "");
      detail.textContent = result.passages.map(hit =>
        engine.excerpt(hit.inTitle ? hit.row.title : hit.row.text, answer.terms, hit.offset)).join("\n…\n");
      source.textContent = "Source: " + engine.excerpt(result.row.source, [], 0);
      button.addEventListener("click", event => {
        if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
            || event.detail > 1 || event.repeat || event.isComposing
            || (event.button !== undefined && event.button !== 0)) return;
        void open(result, capturedAnswer, token, expected);
      });
      resultButtons.push(button); item.append(button, detail, source);
      el["reader-search-results"].append(item);
    }
    el["reader-search-results"].start = start + 1;
    const end = Math.min(start + engine.LIMITS.page, answer.results.length);
    el["reader-search-status"].textContent = answer.total
      ? `Results ${start + 1}–${end} of ${answer.total} matching sections.`
        + (answer.total > answer.results.length ? ` Showing the best ${answer.results.length}; narrow your search for more.` : "")
      : "No matching sections.";
    buttons();
  }
  function run() {
    try {
      admitted();
      // A cancelled index still owns the physical worker until it settles.
      if (flight && changedOwner(flight.owner)) return flight.promise.catch(() => {});
      if (rows) {
        try { current(owner); }
        catch { invalidate(); }
      }
      const query = el["reader-search-query"].value;
      // Admit syntax/size before constructing a worker or cloning source data.
      engine.parseSearchQuery(query);
      if (flight) {
        current(flight.owner);
        if (flight.submitted.token === queryEpoch && flight.submitted.query === query) return settled;
      }
      const submitted = { query, token: ++queryEpoch };
      navigationEpoch++; opening = false; clearResults();
      if (!query.trim()) {
        searching = false;
        el["reader-search-status"].textContent = "Enter words or a quoted phrase to search rendered book text.";
        buttons(); return Promise.resolve();
      }
      searching = true; buttons();
      if (flight) {
        // One replaceable submission per source capture. Repeated Enter does
        // not allocate another waiter or submit another job to the worker.
        Object.assign(flight.submitted, submitted);
        el["reader-search-status"].textContent = "Indexing book text…";
        return settled;
      }
      settled = (async () => {
        try {
          const data = await ensureRows(submitted), expected = owner;
          const { query, token } = submitted;
          const stale = () => disposed || suspended || queryComposing || sourceComposing
            || token !== queryEpoch || el["reader-search-query"].value !== query || changedOwner(expected);
          if (stale()) {
            if (!disposed && rows && !searching)
              el["reader-search-status"].textContent = "Book indexed. Search the current query when ready.";
            return;
          }
          el["reader-search-status"].textContent = "Searching rendered text…";
          const found = await engine.search(data, query, { cancelled: stale });
          if (stale() || !found) return;
          current(expected);
          answer = found; answerQuery = query; page = 0;
          show();
        } catch (error) {
          if (!disposed && submitted.token === queryEpoch) {
            if (error?.code === "STALE_SOURCE") invalidate();
            else clearResults();
            report(error);
          }
        } finally {
          if (submitted.token === queryEpoch) searching = false;
          if (!disposed) buttons();
        }
      })();
      return settled;
    } catch (error) { report(error); buttons(); return Promise.resolve(); }
  }
  function queryChanged() {
    queryEpoch++; navigationEpoch++; searching = opening = false; clearResults();
    el["reader-search-status"].textContent = queryComposing
      ? "Finish composing to search the book."
      : flight ? "Indexing the book. Press Search or Enter to use the current query when ready." : "Press Search or Enter to search the current query.";
    buttons();
  }
  function on(target, type, callback) {
    if (!target) return;
    const handler = event => { if (!disposed) callback(event); };
    target.addEventListener(type, handler); listeners.push(() => target.removeEventListener(type, handler));
  }
  on(el["reader-search-run"], "click", run);
  on(el["reader-search-cancel"], "click", () => invalidate("Book search cancelled and cleared."));
  on(el["reader-search-query"], "input", queryChanged);
  on(el["reader-search-query"], "compositionstart", () => { queryComposing = true; queryChanged(); });
  on(el["reader-search-query"], "compositionend", () => { queryComposing = false; queryChanged(); });
  on(el["reader-search-query"], "keydown", event => {
    if (event.key === "Enter" && event.keyCode !== 229 && !event.repeat && !event.isComposing && !queryComposing
        && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
      event.preventDefault(); void run();
    }
  });
  for (const [id, delta] of [["reader-search-previous", -1], ["reader-search-next", 1]]) {
    on(el[id], "click", () => {
      try {
        admitted(); current(owner);
        if (!answer || page + delta < 0 || (page + delta) * engine.LIMITS.page >= answer.results.length) return;
        page += delta; show();
      } catch (error) { clearResults(); report(error); buttons(); }
    });
  }
  const sourceChanged = () => { if (!capturing) invalidate(); };
  const unsubscribe = collection.subscribe(sourceChanged);
  const unsubscribeSource = controls.subscribeSourceState?.(() => { if (!capturing) invalidate(); });
  for (const id of ["chapter-source", "chapter-path", "chapters", "title", "author", "lang",
    "font", "dark-mode", "font-scale", "toc", "page-numbers"]) {
    on(root.querySelector("#" + id), "input", sourceChanged);
    on(root.querySelector("#" + id), "change", sourceChanged);
  }
  on(root.querySelector("#chapter-source"), "compositionstart", () => { sourceComposing = true; invalidate(); });
  on(root.querySelector("#chapter-source"), "compositionend", () => { sourceComposing = false; invalidate(); });
  buttons();
  return Object.freeze({
    search: run,
    async whenIdle() {
      for (;;) {
        const building = flight?.promise, searching = settled;
        await Promise.allSettled([building, searching]);
        if (building === flight?.promise && searching === settled) return;
        if (!flight && searching === settled) return;
      }
    },
    focus() {
      if (disposed || suspended) return;
      el["reader-search-panel"].open = true;
      el["reader-search-query"].focus();
    },
    suspend() { if (!disposed) { suspended = true; invalidate("Book search paused. Search again after returning."); } },
    resume() { if (!disposed) { suspended = false; sourceComposing = queryComposing = false; buttons(); } },
    dispose() {
      if (disposed) return;
      disposed = true; invalidate();
      unsubscribe(); unsubscribeSource?.();
      for (const remove of listeners) remove();
      worker.dispose();
    },
  });
}
