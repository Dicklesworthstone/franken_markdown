export function createBookSearchEngine() {
  const LIMITS = Object.freeze({
    chapters: 4096,
    entries: 250000,
    characters: 64 * 1024 * 1024,
    query: 512,
    terms: 8,
    results: 200,
    page: 25,
  });
  const fail = (message) => {
    throw new Error(message);
  };
  const text = (value) => (typeof value === "string" ? value : fail("Invalid search text."));
  const pageName = (value) =>
    typeof value === "string" && /^[a-zA-Z0-9_~.-]+\.html$/.test(value) && value.length <= 255
      ? value
      : fail("Invalid chapter destination.");

  function* prepareRows(value) {
    if (
      !value ||
      value.schema !== "fmd-book-search-index-v1" ||
      !Array.isArray(value.chapters) ||
      value.chapters.length < 1 ||
      value.chapters.length > LIMITS.chapters
    ) {
      fail("Unsupported book search index.");
    }
    let characters = 0, work = 0;
    const rows = [],
      pages = new Set();
    const account = (value) => {
      characters += value.length;
      if (characters > LIMITS.characters) fail("Book search text exceeds its size limit.");
      return value;
    };
    for (const chapter of value.chapters) {
      const page = pageName(chapter.page);
      if (pages.has(page.toLowerCase())) fail("Duplicate chapter destination.");
      pages.add(page.toLowerCase());
      const title = account(text(chapter.title));
      const source = account(text(chapter.source));
      if (
        !chapter.index ||
        chapter.index.schema !== "fmd-search-index-v1" ||
        !Array.isArray(chapter.index.entries)
      )
        fail("Unsupported chapter search index.");
      // A title-only row makes empty and heading-less chapters discoverable.
      const add = (body, anchor, heading) => {
        if (rows.length >= LIMITS.entries) fail("Book search has too many entries.");
        rows.push({
          page,
          title,
          source,
          text: account(body),
          anchor: account(anchor),
          heading,
          order: rows.length,
        });
      };
      add(title, "", true);
      if (++work === 1024) { work = 0; yield; }
      for (const entry of chapter.index.entries) {
        if (
          !entry ||
          !["heading", "paragraph", "code", "table", "definition", "math"].includes(entry.kind)
        ) {
          fail("Unsupported search entry kind.");
        }
        add(text(entry.text), text(entry.anchor), entry.kind === "heading");
        if (++work === 1024) { work = 0; yield; }
      }
    }
    return rows;
  }

  function prepare(value) {
    const iterator = prepareRows(value);
    let step = iterator.next();
    while (!step.done) step = iterator.next();
    return step.value;
  }
  // Interactive hosts can admit a large index without monopolizing one task.
  // The synchronous standalone API keeps exactly the same validation and rows.
  async function prepareAsync(value, options = {}) {
    const cancelled = options.cancelled || (() => false);
    const yieldTask = options.yieldTask || (() => new Promise(resolve => setTimeout(resolve, 0)));
    if (cancelled()) return null;
    const iterator = prepareRows(value);
    try {
      let step = iterator.next();
      while (!step.done) {
        if (cancelled()) return null;
        await yieldTask();
        if (cancelled()) return null;
        step = iterator.next();
      }
      return cancelled() ? null : step.value;
    } finally { iterator.return(); }
  }

  // The original term-only parser remains public for existing embedders. The
  // reader uses the same lexer with explicit, bounded query operators enabled.
  function parseQuery(query) {
    return queryParts(query, false).map((part) => part.value);
  }

  function parseSearchQuery(query) {
    const parts = queryParts(query, true), terms = [], excluded = [], filters = [];
    for (const part of parts) {
      if (part.field) filters.push(part);
      else (part.exclude ? excluded : terms).push(part.value);
    }
    if (!terms.length && !filters.some((part) => !part.exclude) && parts.length)
      fail("Add a search word, phrase, path: or title: filter before exclusions.");
    return { terms, excluded, filters };
  }

  function queryParts(query, operators) {
    if (typeof query !== "string" || query.length > LIMITS.query)
      fail("Search is limited to 512 characters.");
    const parts = [];
    let position = 0;
    while (position < query.length) {
      while (position < query.length && /\s/u.test(query[position])) position++;
      if (position === query.length) break;
      let field = "", exclude = false;
      if (operators && query[position] === "-" && position + 1 < query.length &&
          !/\s/u.test(query[position + 1])) {
        exclude = true;
        position++;
      }
      if (operators) {
        const prefix = /^(path|title):/i.exec(query.slice(position));
        if (prefix) {
          field = prefix[1].toLowerCase();
          position += prefix[0].length;
        }
      }
      let value = "";
      if (query[position] === '"') {
        const end = query.indexOf('"', ++position);
        if (end < 0) fail("Close the quotation mark to search for a phrase.");
        value = query.slice(position, end);
        position = end + 1;
        if (position < query.length && !/\s/u.test(query[position]))
          fail("Separate phrases and words with spaces.");
      } else {
        const start = position;
        while (position < query.length && !/\s/u.test(query[position])) position++;
        value = query.slice(start, position);
      }
      value = normalize(value).trim();
      if (!value) {
        if (field || exclude) fail("Give each search filter or exclusion a nonempty value.");
        continue;
      }
      if (!parts.some((part) => part.value === value && part.field === field &&
          part.exclude === exclude)) parts.push({ value, field, exclude });
      if (parts.length > LIMITS.terms) fail("Use at most eight search words, phrases or filters.");
    }
    return parts;
  }

  // Folding final sigma makes caseless matching independent of word context.
  // Canonical decomposition equates composed/decomposed spellings; it does
  // not strip marks or apply compatibility folding to symbols and ligatures.
  const normalize = (value) => value.toLowerCase().replace(/ς/gu, "σ").normalize("NFD").replace(/\s+/gu, " ");
  const CHUNK = 4096,
    NORMALIZATION_TAIL = 256,
    WORK_SLICE = 65536;

  // Bound SOURCE work, not normalized output: long whitespace runs must
  // yield too. Normalize bounded strings in bulk; materialize source maps
  // only for chunks that actually contain a hit, not every byte of the book.
  function* normalizedChunks(value) {
    let position = 0,
      space = false;
    while (position < value.length) {
      const start = position,
        leadingSpace = space;
      // Reserve bounded room to finish a combining sequence. NFD can reorder
      // marks, so cutting immediately before another mark is not a canonical
      // normalization boundary. Never normalize an unbounded hostile sequence.
      position = Math.min(value.length, start + CHUNK - NORMALIZATION_TAIL);
      if (
        position < value.length &&
        /[\uDC00-\uDFFF]/u.test(value[position]) &&
        /[\uD800-\uDBFF]/u.test(value[position - 1])
      )
        position++;
      while (position < value.length && /^\p{M}/u.test(value.slice(position, position + 2))) {
        const width = value.codePointAt(position) > 0xffff ? 2 : 1;
        if (position + width > start + CHUNK)
          fail("A combining sequence exceeds the search normalization work limit.");
        position += width;
      }
      const stop = position,
        folded = normalize(value.slice(start, stop));
      const body = leadingSpace && folded.startsWith(" ") ? folded.slice(1) : folded;
      space = folded.endsWith(" ");
      let offsets;
      yield {
        body,
        work: stop - start,
        offsetAt(index) {
          if (!offsets) {
            // Normalization can expand a scalar and reorder adjacent marks.
            // For each normalized scalar, retain its source origins in stable
            // occurrence order. Canonical reordering preserves that order for
            // equal scalars; matching the bulk output then recovers exact
            // origins without assuming a monotone one-code-unit source map.
            const origins = new Map();
            const record = (scalar, origin) => {
              let queue = origins.get(scalar);
              if (!queue) origins.set(scalar, queue = { values: [], next: 0 });
              queue.values.push(origin);
            };
            let whitespace = leadingSpace;
            for (let at = start; at < stop; ) {
              const scalar = String.fromCodePoint(value.codePointAt(at)),
                origin = at;
              at += scalar.length;
              if (/\s/u.test(scalar)) {
                if (!whitespace) record(" ", origin);
                whitespace = true;
              } else {
                whitespace = false;
                for (const normalized of normalize(scalar)) record(normalized, origin);
              }
            }
            offsets = [];
            for (const scalar of body) {
              const queue = origins.get(scalar);
              const origin = queue && queue.values[queue.next++];
              if (origin === undefined) fail("Search normalization source map is inconsistent.");
              for (let i = 0; i < scalar.length; i++) offsets.push(origin);
            }
          }
          return offsets[index];
        },
      };
    }
  }

  function matcher(terms, positiveCount = terms.length) {
    const longest = Math.max(1, ...terms.map((term) => term.length)),
      all = (1 << positiveCount) - 1,
      forbidden = ((1 << terms.length) - 1) ^ all;
    let tail = "",
      segments = [],
      head = "",
      length = 0,
      mask = 0,
      offset = -1;
    const offsets = Array(positiveCount).fill(-1);
    return {
      add(chunk) {
        const window = tail + chunk.body;
        if (chunk.body.length) segments.push({ chunk, from: 0, length: chunk.body.length });
        for (let i = 0; i < terms.length; i++) {
          if (mask & (1 << i)) continue;
          let at = window.indexOf(terms[i]);
          if (at < 0) continue;
          mask |= 1 << i;
          // Exclusions decide membership, never snippet offsets or ranking.
          if (i >= positiveCount) continue;
          for (const segment of segments) {
            if (at >= segment.length) {
              at -= segment.length;
              continue;
            }
            const source = segment.chunk.offsetAt(segment.from + at);
            offsets[i] = source;
            if (offset < 0 || source < offset) offset = source;
            break;
          }
        }
        head += chunk.body.slice(0, Math.max(0, longest + 2 - head.length));
        length += chunk.body.length;
        // Retain normalized phrase context, plus lazy source-map segments.
        // Empty whitespace chunks neither erase nor grow this bounded tail.
        const keep = Math.min(longest - 1, window.length);
        tail = keep ? window.slice(-keep) : "";
        let drop = window.length - keep,
          first = 0;
        while (first < segments.length && drop >= segments[first].length) {
          drop -= segments[first++].length;
        }
        if (first) segments = segments.slice(first);
        if (drop && segments.length) {
          segments[0].from += drop;
          segments[0].length -= drop;
        }
        // A negative match rejects the section immediately. In its absence we
        // MUST scan the remaining source when exclusions exist: a match at EOF
        // invalidates even an exact heading or an earlier complete passage.
        return Boolean(mask & forbidden) ||
          (!forbidden && mask === all && length > longest + 2);
      },
      result() {
        return {
          mask: mask & all,
          excluded: Boolean(mask & forbidden),
          offset,
          offsets,
          prefix: positiveCount > 0 && head.startsWith(terms[0]),
          exact: positiveCount === 1 && length === head.length && head.trim() === terms[0],
        };
      },
    };
  }
  const compare = (a, b) => b.score - a.score || a.row.order - b.row.order;
  function retain(best, result) {
    if (best.length === LIMITS.results && compare(result, best[best.length - 1]) >= 0) return;
    let low = 0,
      high = best.length;
    while (low < high) {
      const middle = (low + high) >>> 1;
      if (compare(result, best[middle]) < 0) high = middle;
      else low = middle + 1;
    }
    best.splice(low, 0, result);
    if (best.length > LIMITS.results) best.pop();
  }

  async function search(rows, query, options = {}) {
    const { terms, excluded, filters } = parseSearchQuery(query);
    const matchingTerms = terms.concat(excluded);
    const cancelled = options.cancelled || (() => false);
    const yieldTask = options.yieldTask || (() => new Promise((resolve) => setTimeout(resolve, 0)));
    if (!terms.length && !filters.length) return { results: [], total: 0, terms };
    const results = [],
      all = (1 << terms.length) - 1;
    let total = 0,
      work = 0,
      visited = 0;
    const scan = async (value, needles = matchingTerms, positiveCount = terms.length) => {
      if (cancelled()) return null;
      const match = matcher(needles, positiveCount);
      if (!needles.length) return match.result();
      for (const chunk of normalizedChunks(value)) {
        const done = match.add(chunk);
        work += chunk.work;
        if (work >= WORK_SLICE) {
          await yieldTask();
          work = 0;
          visited = 0;
          if (cancelled()) return null;
        }
        if (done) break;
      }
      return match.result();
    };
    // Prepared rows are chapter-contiguous. Keep only the last title summary,
    // not another full-sized lowercase copy or one cache entry per paragraph.
    let lastTitle, titleMatch, lastPage, chapterAllowed = true;
    const admitsChapter = async (row) => {
      for (const filter of filters) {
        // Metadata uses the same bounded Unicode scanner as body text. Source
        // paths are literal text, not regexes, globs, URLs or filesystem reads.
        const value = text(filter.field === "path" ? row.source : row.title);
        const result = await scan(value, [filter.value], 1);
        if (!result) return null;
        if (Boolean(result.mask) === filter.exclude) return false;
      }
      return true;
    };
    // A section is the contiguous run owned by one emitted anchor. Match all
    // its entries together, but keep each phrase inside a real entry: joining
    // strings would manufacture phrases and lose the original source offsets.
    let section = null,
      representative = null,
      partial = null,
      coverage = 0,
      sectionExcluded = false,
      witnesses = [];
    const witness = (row, match, i, inTitle = false) => ({
      row, offset: match.offsets[i], inTitle,
    });
    const passages = (evidence) => {
      const ordered = evidence.filter(Boolean).sort((a, b) =>
        a.row.order - b.row.order || Number(b.inTitle) - Number(a.inTitle) || a.offset - b.offset);
      const selected = [];
      for (const hit of ordered) {
        const previous = selected[selected.length - 1];
        // Nearby hits in the same source field share one bounded excerpt.
        if (!previous || previous.row !== hit.row || previous.inTitle !== hit.inTitle ||
            hit.offset - previous.offset > 100) selected.push(hit);
      }
      return selected;
    };
    const flush = () => {
      if (!sectionExcluded && coverage === all && (representative || partial)) {
        const result = representative || {
          row: partial.row, score: -1, offset: partial.offset,
          titleOffset: partial.titleOffset, passages: passages(witnesses),
        };
        total++;
        retain(results, result);
      }
      representative = partial = null;
      coverage = 0;
      sectionExcluded = false;
      witnesses = [];
    };
    for (const row of rows) {
      if (cancelled()) return null;
      // Count skipped rows too: filters and a rejected section must never turn
      // a large index into an uninterruptible metadata-only loop.
      if (++visited >= 128) {
        await yieldTask();
        work = 0;
        visited = 0;
        if (cancelled()) return null;
      }
      const key = row.page + "#" + row.anchor;
      if (key !== section) {
        flush();
        section = key;
      }
      if (row.page !== lastPage) {
        chapterAllowed = await admitsChapter(row);
        if (chapterAllowed === null) return null;
        lastPage = row.page;
      }
      if (!chapterAllowed || sectionExcluded) continue;
      if (row.title !== lastTitle) {
        titleMatch = await scan(row.title);
        if (!titleMatch) return null;
        lastTitle = row.title;
      }
      if (titleMatch.excluded) {
        // Every section inherits the chapter title, including empty chapters.
        chapterAllowed = false;
        sectionExcluded = true;
        continue;
      }
      const body = row.text === lastTitle ? titleMatch : await scan(row.text);
      if (!body || cancelled()) return null;
      if (body.excluded) {
        sectionExcluded = true;
        continue;
      }
      coverage |= body.mask | titleMatch.mask;
      const local = [];
      let bodyTerms = 0;
      for (let i = 0; i < terms.length; i++) {
        if (body.mask & (1 << i)) {
          bodyTerms++;
          local[i] = witness(row, body, i);
          // Prefer an actual passage over inherited chapter-title evidence.
          if (!witnesses[i] || witnesses[i].inTitle) witnesses[i] = local[i];
        } else if (titleMatch.mask & (1 << i)) {
          local[i] = witness(row, titleMatch, i, true);
          if (!witnesses[i]) witnesses[i] = local[i];
        }
      }
      if (bodyTerms && (!partial || bodyTerms > partial.bodyTerms ||
          (bodyTerms === partial.bodyTerms && row.heading && !partial.row.heading))) {
        partial = { row, bodyTerms, offset: body.offset, titleOffset: titleMatch.offset };
      }
      if ((body.mask | titleMatch.mask) === all) {
        const inBody = body.mask === all;
        const score =
          (inBody ? 20 : 0) +
          (row.heading ? 10 : 0) +
          (body.exact ? 30 : 0) +
          (inBody && body.prefix ? 5 : 0);
        const result = { row, score, offset: body.offset, titleOffset: titleMatch.offset,
          passages: terms.length ? passages(local) : [{ row, offset: 0, inTitle: false }] };
        if (!representative || compare(result, representative) < 0) representative = result;
      }
    }
    if (cancelled()) return null;
    flush();
    return { results, total, terms };
  }

  function excerpt(value, terms, offset) {
    // Production callers pass the source coordinate already found by search:
    // rendering/paginating results must not synchronously rescan giant entries.
    // Keep the two-argument API, using the identical bounded-memory matcher.
    if (offset === undefined) {
      const normalized = terms.map(normalize).filter(Boolean);
      offset = -1;
      if (normalized.length) {
        const match = matcher(normalized);
        for (const chunk of normalizedChunks(value)) {
          if (match.add(chunk)) break;
        }
        offset = match.result().offset;
      }
    }
    const original = Number.isInteger(offset) ? Math.max(0, Math.min(value.length, offset)) : 0;
    let start = Math.max(0, original - 65),
      end = Math.min(value.length, start + 260);
    if (start > 0 && /[\uDC00-\uDFFF]/u.test(value[start])) start--;
    if (end < value.length && /[\uDC00-\uDFFF]/u.test(value[end])) end++;
    return (start ? "…" : "") + value.slice(start, end) + (end < value.length ? "…" : "");
  }

  function mount(document, address) {
    const get = (id) => document.getElementById(id);
    const input = get("query"),
      form = get("search-form"),
      status = get("status");
    const help = get("search-help");
    if (help) help.textContent =
      'All words must match within a section or its chapter title. Quote phrases. ' +
      'Narrow chapters with path:guide/ or title:"User Guide"; exclude sections with ' +
      '-obsolete or -"old API". Quote a leading operator to search for it literally. ' +
      'Press Search or Enter to save a search in the address bar. ' +
      'Search runs locally; no network connection is needed.';
    const list = get("results"),
      previous = get("previous"),
      next = get("next");
    let rows;
    try {
      rows = prepare(JSON.parse(get("search-data").textContent));
    } catch (error) {
      status.textContent = error.message;
      input.disabled = true;
      return null;
    }
    // This becomes a reusable page control, like the existing pager. Disposal
    // hides it; remounting the same document reuses its ID instead of appending
    // another link. It never contains book text or a caller-supplied address.
    let permalink = get("search-permalink");
    if (!permalink) {
      permalink = document.createElement("a");
      permalink.id = "search-permalink";
      form.append(permalink);
    }
    permalink.textContent = "Link to these results";
    permalink.hidden = true;
    const view = document.defaultView;
    const pageAddress = () => {
      try {
        const url = new URL(document.location.href);
        return ["file:", "https:", "http:"].includes(url.protocol) ? url : null;
      } catch (_) {
        return null;
      }
    };
    const originalAddress = pageAddress();
    const samePage = (url) => url && originalAddress &&
      url.protocol === originalAddress.protocol && url.host === originalAddress.host &&
      url.pathname === originalAddress.pathname;
    const resultAddress = (query, page) => {
      const url = pageAddress();
      if (!samePage(url)) return null;
      url.searchParams.delete("page");
      if (query.trim()) {
        url.searchParams.set("q", query);
        if (page > 0) url.searchParams.set("page", String(page + 1));
      } else {
        url.searchParams.delete("q");
      }
      return url.href;
    };
    const remember = (query, page) => {
      try {
        const href = resultAddress(query, page);
        if (href && href !== document.location.href && view?.history)
          view.history.pushState(null, "", href);
      } catch (_) {
        // Local/embedded contexts may refuse History API writes. Search and
        // the explicit permalink still work; history is never a render gate.
      }
    };
    const requested = (raw) => {
      try {
        const url = new URL(raw), number = url.searchParams.get("page") || "1";
        return {
          query: (url.searchParams.get("q") || "").slice(0, LIMITS.query + 1),
          page: /^[1-9][0-9]{0,8}$/.test(number)
            ? Math.min(Number(number) - 1, Math.ceil(LIMITS.results / LIMITS.page) - 1) : 0,
        };
      } catch (_) {
        return { query: "", page: 0 };
      }
    };
    let generation = 0,
      timer,
      answer = null,
      answerQuery = "",
      page = 0,
      composing = false,
      disposed = false;
    const listeners = [];
    const listen = (element, type, callback) => {
      // Fence callbacks already captured by a dispatcher before disposal too.
      const handler = (event) => {
        if (!disposed) callback(event);
      };
      element.addEventListener(type, handler);
      listeners.push([element, type, handler]);
    };
    const clear = () => {
      answer = null;
      answerQuery = "";
      page = 0;
      list.replaceChildren();
      permalink.hidden = true;
      previous.disabled = next.disabled = true;
    };
    const show = () => {
      if (disposed || composing || !answer || input.value !== answerQuery) return;
      list.replaceChildren();
      const start = page * LIMITS.page;
      for (const result of answer.results.slice(start, start + LIMITS.page)) {
        const row = result.row,
          item = document.createElement("li");
        const link = document.createElement("a"),
          detail = document.createElement("p");
        link.href = "./" + row.page + (row.anchor ? "#" + encodeURIComponent(row.anchor) : "");
        link.textContent =
          excerpt(row.title, answer.terms, result.titleOffset) +
          (row.anchor ? " — " + excerpt(row.anchor, [], 0) : "");
        detail.textContent = result.passages.map((hit) =>
          excerpt(hit.inTitle ? hit.row.title : hit.row.text, answer.terms, hit.offset)
        ).join("\n…\n");
        const source = document.createElement("p");
        source.textContent = "Source: " + excerpt(row.source, [], 0);
        item.append(link, detail, source);
        list.append(item);
      }
      list.start = start + 1;
      const end = Math.min(start + LIMITS.page, answer.results.length);
      status.textContent = answer.total
        ? `Results ${start + 1}–${end} of ${answer.total} matching sections.` +
          (answer.total > answer.results.length
            ? ` Showing the best ${answer.results.length}; narrow your search for more.`
            : "")
        : "No matching sections.";
      previous.disabled = page === 0;
      next.disabled = end === answer.results.length;
      const href = resultAddress(answerQuery, page);
      if (href) permalink.href = href;
      permalink.hidden = !href;
    };
    const run = async (token, requestedPage = 0, save = false) => {
      if (disposed || composing || token !== generation) return;
      const query = input.value;
      clear();
      if (!query.trim()) {
        status.textContent = "Enter words or a quoted phrase to search this book.";
        if (save) remember("", 0);
        return;
      }
      const stale = () => disposed || composing || token !== generation || input.value !== query;
      status.textContent = "Searching…";
      try {
        const result = await search(rows, query, { cancelled: stale });
        if (stale() || !result) return;
        answer = result;
        answerQuery = query;
        page = Math.min(requestedPage, Math.max(0, Math.ceil(answer.results.length / LIMITS.page) - 1));
        show();
        if (save) remember(query, page);
      } catch (error) {
        if (!stale()) {
          clear();
          status.textContent = error.message;
        }
      }
    };
    const schedule = (event) => {
      clearTimeout(timer);
      const token = ++generation;
      clear();
      if (composing || event?.isComposing) {
        status.textContent = "Finish composing to search this book.";
        return;
      }
      status.textContent = input.value.trim()
        ? "Ready to search…"
        : "Enter words or a quoted phrase to search this book.";
      timer = setTimeout(() => { void run(token); }, 150);
    };
    listen(form, "submit", (event) => {
      event.preventDefault();
      if (composing || event.isComposing) return;
      clearTimeout(timer);
      void run(++generation, 0, true);
    });
    listen(input, "input", schedule);
    listen(input, "compositionstart", () => {
      composing = true;
      schedule();
    });
    listen(input, "compositionend", () => {
      composing = false;
      schedule();
    });
    listen(input, "keydown", (event) => {
      if (event.key === "Escape" && !composing && !event.isComposing && event.keyCode !== 229) {
        event.preventDefault();
        clearTimeout(timer);
        generation++;
        input.value = "";
        clear();
        remember("", 0);
        status.textContent = "Search cleared.";
      }
    });
    listen(previous, "click", () => {
      if (!composing && answer && input.value === answerQuery && page > 0) {
        page--;
        show();
        remember(answerQuery, page);
      }
    });
    listen(next, "click", () => {
      if (!composing && answer && input.value === answerQuery &&
          (page + 1) * LIMITS.page < answer.results.length) {
        page++;
        show();
        remember(answerQuery, page);
      }
    });
    const restore = (raw) => {
      clearTimeout(timer);
      const state = requested(raw);
      composing = false;
      input.value = state.query;
      void run(++generation, state.page);
    };
    if (view?.addEventListener) listen(view, "popstate", () => {
      const url = pageAddress();
      if (samePage(url)) restore(url.href);
    });
    try {
      restore(address || document.location.href);
    } catch (_) {
      /* An opaque local origin does not prevent explicit searches. */
    }
    return {
      dispose() {
        if (disposed) return;
        disposed = true;
        generation++;
        clearTimeout(timer);
        for (const [element, type, handler] of listeners)
          element.removeEventListener(type, handler);
        listeners.length = 0;
        rows = [];
        clear();
      },
    };
  }

  return Object.freeze({ LIMITS, prepare, prepareAsync, parseQuery, parseSearchQuery, search, excerpt, mount });
}
