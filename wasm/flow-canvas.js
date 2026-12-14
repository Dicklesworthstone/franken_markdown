// Canvas presentation for measured flow snapshots. No Markdown/font parser,
// fillText(), DOM insertion, URL loading, or implicit worker/session ownership.

import { validateOutlineBatch } from "./flow_outlines.mjs";
import { FlowError, identity, coveringViewport, validateViewportPage } from "./flow_session.mjs";

/** Host-owned horizontal layout with exact glyphs, source clusters and baselines. */
export const HOST_POSITIONED_HORIZONTAL_PROFILE = "host-positioned-horizontal-v1";
const BUNDLED_PROFILE = "bundled-simple-ltr";
const fail = (code, message) => {
  throw new FlowError(code, message);
};
const DEFAULT_LIMITS = Object.freeze({
  maxPixels: 16777216,
  maxScannedItems: 500000,
  maxVisibleItems: 10000,
  maxGlyphs: 50000,
  maxDrawCommands: 2000000,
  maxCachedGlyphs: 2048,
  maxCachedCommands: 262144,
  maxFrameCommands: 1048576,
  maxSourceTextUnits: 1048576,
});
const MAX_DISPLAY_PATH_COMMANDS = 65536;
const MAX_DISPLAY_TOTAL_PATH_COMMANDS = 262144;
// Source-only break hints cost validation work even though they paint no glyphs.
const MAX_SOURCE_HINT_UNITS = 65536;
const DEFAULT_COLORS = Object.freeze({
  background: "#ffffff",
  text: "#1f2328",
  heading: "#1f2328",
  code: "#1f2328",
  "tok-kw": "#cf222e",
  "tok-ty": "#953800",
  "tok-fn": "#8250df",
  "tok-st": "#0a3069",
  "tok-nu": "#0550ae",
  "tok-cm": "#6e7781",
  "tok-op": "#1f2328",
  "tok-pn": "#1f2328",
  link: "#0969da",
  border: "#d0d7de",
  "table-border": "#d0d7de",
  accent: "#0969da",
  quote: "#656d76",
  muted: "#656d76",
  strikethrough: "#656d76",
  selection: "#c8e1ff",
});
const number = (n, name, max = 1e12) => {
  if (typeof n !== "number" || !Number.isFinite(n) || Math.abs(n) > max)
    fail("INVALID_ARGUMENT", `${name} must be a finite bounded number`);
  return n;
};
const uint = (n, name, max) => {
  if (!Number.isSafeInteger(n) || n < 0 || n > max) fail("INVALID_ARGUMENT", `invalid ${name}`);
  return n;
};
function fields(value, allowed) {
  if (!value || typeof value !== "object" || Array.isArray(value))
    fail("INVALID_OPTIONS", "options must be an object");
  for (const key of Object.keys(value))
    if (!allowed.includes(key)) fail("INVALID_OPTIONS", `unknown option: ${key}`);
}
function token(value) {
  if (!value || typeof value !== "object")
    fail("INVALID_IDENTITY", "a display revision token is required");
  return Object.freeze({
    revision: identity(value.revision),
    layoutRevision: identity(value.layoutRevision),
  });
}
function same(a, b) {
  return a.revision === b.revision && a.layoutRevision === b.layoutRevision;
}
function rect(value) {
  if (!value) fail("INVALID_WASM_RESPONSE", "missing display bounds");
  const r = {
    x: number(value.x, "x"),
    y: number(value.y, "y"),
    width: number(value.width, "width"),
    height: number(value.height, "height"),
  };
  if (r.width < 0 || r.height < 0) fail("INVALID_WASM_RESPONSE", "negative display extent");
  number(r.x + r.width, "right");
  number(r.y + r.height, "bottom");
  return Object.freeze(r);
}
function intersect(a, b) {
  const x = Math.max(a.x, b.x),
    y = Math.max(a.y, b.y);
  return {
    x,
    y,
    width: Math.max(0, Math.min(a.x + a.width, b.x + b.width) - x),
    height: Math.max(0, Math.min(a.y + a.height, b.y + b.height) - y),
  };
}
function surface(width, height) {
  if (typeof OffscreenCanvas === "function") return new OffscreenCanvas(width, height);
  if (typeof document !== "undefined") {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }
  fail(
    "CANVAS_UNAVAILABLE",
    "supply a canvasFactory when OffscreenCanvas and document are unavailable",
  );
}
function abortError(signal, external) {
  return external
    ? new FlowError("ABORTED", "Canvas paint was aborted")
    : signal.reason instanceof FlowError
      ? signal.reason
      : new FlowError("RENDER_SUPERSEDED", "a newer paint replaced this one");
}
function wait(value, signals) {
  // Cancel waiting, NOT the session request. In-flight worker cancellation would
  // destroy the editing session; abandoning a paint must never do that.
  return new Promise((resolve, reject) => {
    const listeners = [];
    const cleanup = () => {
      for (const [signal, listener] of listeners) signal.removeEventListener("abort", listener);
    };
    let done = false;
    const finish = (f, result) => {
      if (!done) {
        done = true;
        cleanup();
        f(result);
      }
    };
    for (const [signal, external] of signals) {
      if (!signal) continue;
      const listener = () => finish(reject, abortError(signal, external));
      if (signal.aborted) listener();
      else if (!done) {
        signal.addEventListener("abort", listener, { once: true });
        listeners.push([signal, listener]);
      }
    }
    // Observe even an abandoned request's rejection; do not leak an unhandled
    // rejection when a late worker reply arrives after a superseding paint.
    Promise.resolve(value).then(
      (v) => finish(resolve, v),
      (e) => finish(reject, e),
    );
  });
}
function lineKey(plan) {
  return `${plan.bounds.y}/${plan.bounds.height}`;
}
function key(fontId, glyphId) {
  return `${fontId}/${glyphId}`;
}
function canvasProfile(value) {
  if (value !== BUNDLED_PROFILE && value !== HOST_POSITIONED_HORIZONTAL_PROFILE)
    fail("UNSUPPORTED_DISPLAY_ITEM", "unsupported Canvas shaping profile");
  return value;
}

/** Exclusively owns the target's 2D drawing state, not its CSS size or session.
 * One immutable viewport is staged, then blitted after revision checks. Pixels
 * and paths are bounded separately. Async failures leave the last frame intact.
 */
export class FlowCanvasRenderer {
  #canvas;
  #factory;
  #limits;
  #colors;
  #cache = new Map();
  #cachedCommands = 0;
  #metrics = new Map();
  #cacheOwner = null;
  #providerKeys = new WeakMap();
  #abort = null;
  #disposed = false;
  #presented = null;

  constructor(canvas, options = {}) {
    fields(options, ["canvasFactory", "limits", "colors"]);
    if (!canvas || typeof canvas.getContext !== "function")
      fail("CANVAS_UNAVAILABLE", "a Canvas or OffscreenCanvas is required");
    this.#canvas = canvas;
    this.#factory = options.canvasFactory ?? surface;
    if (typeof this.#factory !== "function")
      fail("INVALID_OPTIONS", "canvasFactory must be a function");
    fields(options.limits ?? {}, Object.keys(DEFAULT_LIMITS));
    this.#limits = { ...DEFAULT_LIMITS, ...options.limits };
    for (const name of Object.keys(DEFAULT_LIMITS))
      uint(this.#limits[name], name, DEFAULT_LIMITS[name]);
    fields(options.colors ?? {}, Object.keys(DEFAULT_COLORS));
    this.#colors = { ...DEFAULT_COLORS, ...options.colors };
    for (const value of Object.values(this.#colors)) {
      if (
        typeof value !== "string" ||
        value.length > 128 ||
        (typeof CSS !== "undefined" && !CSS.supports("color", value))
      )
        fail("INVALID_OPTIONS", "palette entries must be CSS colors");
    }
  }

  get disposed() {
    return this.#disposed;
  }
  get frame() {
    return this.#presented?.frame ?? null;
  }
  get cacheStats() {
    return Object.freeze({ glyphs: this.#cache.size, commands: this.#cachedCommands });
  }
  clearCache() {
    this.#cache.clear();
    this.#metrics.clear();
    this.#cachedCommands = 0;
  }
  /** Immediately stop showing a revoked/stale snapshot without a new render. */
  clear() {
    this.#abort?.abort(new FlowError("RENDER_SUPERSEDED", "Canvas output was cleared"));
    this.#presented = null;
    this.#canvas.width = this.#canvas.width;
  }
  dispose() {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#abort?.abort(new FlowError("RENDERER_DISPOSED", "Canvas renderer was disposed"));
    this.clearCache();
    this.#presented = null;
    this.#canvas.width = this.#canvas.width;
  }

  async render(session, options = {}) {
    if (this.#disposed) fail("RENDERER_DISPOSED", "Canvas renderer was disposed");
    fields(options, [
      "width",
      "height",
      "scrollX",
      "scrollY",
      "pixelRatio",
      "token",
      "signal",
      "resolveImage",
      "selection",
    ]);
    if (
      !session ||
      typeof session.snapshot !== "function" ||
      typeof session.glyphOutlines !== "function"
    ) {
      fail(
        "UNSUPPORTED_WASM_PACKAGE",
        "Canvas rendering requires a flow session with glyphOutlines support",
      );
    }
    const width = number(options.width ?? session.layoutOptions.viewportWidth, "width", 16384);
    const height = number(options.height ?? 600, "height", 16384);
    const pixelRatio = number(options.pixelRatio ?? 1, "pixelRatio", 8);
    if (width <= 0 || height <= 0 || pixelRatio <= 0)
      fail("INVALID_OPTIONS", "viewport and pixel ratio must be positive");
    const pixelsWide = Math.ceil(width * pixelRatio),
      pixelsHigh = Math.ceil(height * pixelRatio);
    if (
      pixelsWide > 16384 ||
      pixelsHigh > 16384 ||
      pixelsWide * pixelsHigh > this.#limits.maxPixels
    ) {
      fail("BUDGET_EXCEEDED", "Canvas pixel budget exceeded");
    }
    const view = rect({ x: options.scrollX ?? 0, y: options.scrollY ?? 0, width, height });
    const expected = token(options.token ?? session.token);
    const signal = options.signal;
    if (
      signal !== undefined &&
      (!signal ||
        typeof signal.aborted !== "boolean" ||
        typeof signal.addEventListener !== "function" ||
        typeof signal.removeEventListener !== "function")
    ) {
      fail("INVALID_OPTIONS", "signal must be an AbortSignal");
    }
    const resolveImage = options.resolveImage;
    if (resolveImage !== undefined && typeof resolveImage !== "function")
      fail("INVALID_OPTIONS", "resolveImage must be a function");
    let selection = [];
    if (options.selection !== undefined) {
      if (
        !same(token(options.selection), expected) ||
        !Array.isArray(options.selection.rectangles)
      ) {
        fail("STALE_LAYOUT", "selection does not belong to the requested display");
      }
      if (options.selection.rectangles.length > this.#limits.maxVisibleItems)
        fail("BUDGET_EXCEEDED", "too many selection rectangles");
      selection = options.selection.rectangles.map(rect);
    }
    if (signal?.aborted) throw abortError(signal, true);
    this.#abort?.abort(new FlowError("RENDER_SUPERSEDED", "a newer paint replaced this one"));
    const attempt = new AbortController();
    this.#abort = attempt;
    const signals = [
      [attempt.signal, false],
      [signal, true],
    ];
    const check = () => {
      for (const [s, external] of signals) if (s?.aborted) throw abortError(s, external);
      if (session.disposed) fail("SESSION_DISPOSED", "the drawing session has been disposed");
      if (!same(token(session.token), expected))
        fail("STALE_LAYOUT", "layout changed while preparing Canvas output");
    };
    const read = async (value) => {
      const result = await wait(value, signals);
      check();
      return result;
    };
    check();
    // A resolved Promise only yields to other microtasks. Use an actual event
    // loop turn so input, abort and replacement paints can interrupt expensive
    // synchronous sessions and warm-cache drawing. Never signal the worker.
    let work = 0;
    const checkpoint = (cost = 1) => {
      work += cost;
      if (work < 4096) return null;
      work = 0;
      check();
      return read(new Promise((resolve) => setTimeout(resolve, 0)));
    };
    // Negotiate once per paint. A method name alone is not a capability, and
    // a rejected indexed read must never trigger an unbounded snapshot retry.
    const indexed = session.supportsViewport === true;
    if (indexed && typeof session.viewport !== "function") {
      fail("UNSUPPORTED_WASM_PACKAGE", "session advertises indexed viewports without a viewport method");
    }
    const viewport = indexed ? coveringViewport(view) : null;
    const plans = [],
      need = new Map(),
      outlines = new Map(),
      metrics = new Map();
    const requireFont = (id) => {
      if (!need.has(id)) need.set(id, new Set());
    };
    let offset = 0,
      total = null,
      totalBounds = null,
      shapingProfile = null,
      glyphCount = 0,
      sourceHintUnits = 0,
      sourceTextUnits = 0,
      frameCommands = 0,
      displayCommands = 0;
    let clips = [], scannedItems = 0, receivedItems = 0;
    while (true) {
      let page, next;
      if (indexed) {
        const query = { viewport, afterIndex: offset, limit: 256, glyphs: true, token: expected };
        const received = await read(session.viewport(query));
        const profile = canvasProfile(received?.shapingProfile);
        page = validateViewportPage(received, query, expected, profile);
        next = page.nextIndex;
        scannedItems += page.visitedEntries;
      } else {
        page = await read(session.snapshot({ offset, limit: 256, glyphs: true, token: expected }));
        if (page?.schemaVersion !== 1 || !same(token(page), expected) || page.offset !== offset
            || !Number.isSafeInteger(page.total) || page.total < offset || !Array.isArray(page.items)
            || page.items.length !== Math.min(256, page.total - offset)
            || page.nextOffset !== (offset + page.items.length < page.total ? offset + page.items.length : null)) {
          fail("INVALID_WASM_RESPONSE", "inconsistent drawing page");
        }
        if (page.total > this.#limits.maxScannedItems) fail("BUDGET_EXCEEDED", "drawing inventory exceeds scan budget");
        next = page.nextOffset;
        scannedItems += page.items.length;
      }
      const profile = canvasProfile(page.shapingProfile);
      if (shapingProfile !== null && profile !== shapingProfile)
        fail("INVALID_WASM_RESPONSE", "drawing shaping profile changed between pages");
      shapingProfile = profile;
      const positioned = profile === HOST_POSITIONED_HORIZONTAL_PROFILE;
      if (scannedItems > this.#limits.maxScannedItems) fail("BUDGET_EXCEEDED", "drawing query exceeds scan budget");
      const boundsForPage = rect(page.totalBounds);
      if ((total !== null && page.total !== total) || (totalBounds !== null
          && Object.keys(totalBounds).some(key => totalBounds[key] !== boundsForPage[key]))) {
        fail("INVALID_WASM_RESPONSE", "drawing inventory changed between pages");
      }
      total = page.total; totalBounds ??= boundsForPage;
      receivedItems += page.items.length;
      let sequentialIndex = offset;
      for (const item of page.items) {
        const pause = checkpoint();
        if (pause) await pause;
        // Indexed pages retain sparse ORIGINAL item IDs. Their effective clips
        // include ancestors omitted by the spatial query; never reconstruct a
        // clip stack from a sparse page or renumber items as visible ordinals.
        if (!indexed && item?.index !== sequentialIndex++) fail("INVALID_WASM_RESPONSE", "drawing items are not in stream order");
        const index = item.index;
        const bounds = rect(item.bounds);
        if (!indexed) {
          clips = clips.filter(clip => clip.end > index);
          if (item.kind === "clip") {
            uint(item.childCount, "clip child count", total - index - 1);
            if (clips.length >= 64) fail("BUDGET_EXCEEDED", "Canvas clip nesting exceeds 64");
            if (item.childCount) clips.push({ bounds, end: index + item.childCount + 1 });
            continue;
          }
        }
        if (bounds.y + bounds.height <= view.y || bounds.y >= view.y + view.height) continue;
        if (item.kind === "anchor") continue; // Interaction remains in the session.
        const clip = indexed ? intersect(view, rect(item.effectiveClip))
          : clips.reduce((area, active) => intersect(area, active.bounds), view);
        // Retain every text fragment at visible Y, even outside horizontal view,
        // so a style at the other end of a line cannot change its baseline on scroll.
        if (
          item.kind !== "text" &&
          (!intersect(bounds, clip).width || !intersect(bounds, clip).height)
        )
          continue;
        if (plans.length >= this.#limits.maxVisibleItems)
          fail("BUDGET_EXCEEDED", "too many visible drawing items");
        if (item.kind === "text") {
          const planning = textPlan(item, bounds, clip, this.#limits.maxGlyphs - glyphCount,
            MAX_SOURCE_HINT_UNITS - sourceHintUnits, positioned,
            this.#limits.maxSourceTextUnits - sourceTextUnits);
          let part = planning.next();
          while (!part.done) {
            const pause = checkpoint(part.value);
            if (pause) await pause;
            part = planning.next();
          }
          const plan = part.value;
          glyphCount += plan.glyphs.length;
          sourceHintUnits += plan.sourceHintUnits;
          sourceTextUnits += plan.sourceTextUnits;
          requireFont(plan.fontId);
          for (const glyph of plan.glyphs) {
            requireFont(glyph.fontId);
            need.get(glyph.fontId).add(glyph.glyphId);
            const pause = checkpoint();
            if (pause) await pause;
          }
          plans.push(plan);
        } else if (item.kind === "path") {
          const plan = displayPathPlan(item, bounds, clip,
            Math.min(this.#limits.maxFrameCommands - frameCommands,
              MAX_DISPLAY_TOTAL_PATH_COMMANDS - displayCommands));
          frameCommands += plan.commands.length;
          displayCommands += plan.commands.length;
          plans.push(plan);
          // Match outline batches: validate and own the complete bounded item
          // before yielding, so a custom provider cannot mutate admitted ink.
          const pause = checkpoint(plan.commands.length);
          if (pause) await pause;
        } else if (item.kind === "vector") {
          if (
            ![
              "horizontal-rule",
              "table-border",
              "callout-accent-bar",
              "checkbox-outline",
              "checkbox-check",
            ].includes(item.shape)
          ) {
            fail(
              "UNSUPPORTED_DISPLAY_ITEM",
              "diagram routes require full path geometry, not a guessed bounding-box drawing",
            );
          }
          const stroke = number(item.strokeWidth, "stroke width", 1000000);
          if (stroke < 0) fail("INVALID_WASM_RESPONSE", "negative stroke width");
          plans.push({
            kind: "vector",
            bounds,
            clip,
            shape: item.shape,
            stroke,
            color: item.colorRole,
          });
        } else if (item.kind === "image") {
          if (
            typeof item.isResolved !== "boolean" ||
            typeof item.destination !== "string" ||
            typeof item.altText !== "string"
          ) {
            fail("INVALID_WASM_RESPONSE", "invalid image descriptor");
          }
          plans.push({
            kind: "image",
            bounds,
            clip,
            image: null,
            info: Object.freeze({
              requestId: identity(item.requestId),
              destination: item.destination,
              altText: item.altText,
              isResolved: item.isResolved,
              bounds,
            }),
          });
        } else fail("UNSUPPORTED_DISPLAY_ITEM", "unknown display primitive");
      }
      if (next === null) break;
      offset = next;
    }
    // Bundled IDs identify immutable font bytes across sessions. Host IDs are
    // scoped to the exact provider object: a captured system face named "1"
    // must never reuse a different provider's outline or a bundled-font entry.
    // A weak key avoids retaining the provider's source/resources after clear().
    let cacheOwner = null;
    if (shapingProfile === HOST_POSITIONED_HORIZONTAL_PROFILE) {
      cacheOwner = this.#providerKeys.get(session);
      if (!cacheOwner) {
        cacheOwner = Object.freeze({});
        this.#providerKeys.set(session, cacheOwner);
      }
    }
    if (cacheOwner !== this.#cacheOwner) {
      this.clearCache();
      this.#cacheOwner = cacheOwner;
    }
    const retain = (id, glyphId, entry) => {
      const k = key(id, glyphId);
      if (outlines.has(k)) return;
      frameCommands += entry.commands.length;
      if (frameCommands > this.#limits.maxFrameCommands)
        fail("BUDGET_EXCEEDED", "visible paths exceed frame budget");
      outlines.set(k, entry);
    };
    for (const [id, ids] of need) {
      const missing = [];
      const known = this.#metrics.get(id);
      if (known) metrics.set(id, known);
      for (const glyphId of ids) {
        const pause = checkpoint();
        if (pause) await pause;
        const k = key(id, glyphId),
          entry = this.#cache.get(k);
        if (entry) {
          this.#cache.delete(k);
          this.#cache.set(k, entry);
          retain(id, glyphId, entry);
        } else missing.push(glyphId);
      }
      // Empty batch requests metrics for a primary font whose glyphs all fell
      // back to other faces. No invented metrics or substitute face is used.
      for (
        let start = 0;
        start < missing.length || (start === 0 && !metrics.has(id));
        start += 256
      ) {
        const requested = missing.slice(start, start + 256);
        const batch = validateOutlineBatch(
          await read(session.glyphOutlines(id, requested)),
          id,
          requested,
        );
        const m = Object.freeze({
          unitsPerEm: batch.unitsPerEm,
          ascent: batch.ascent,
          descent: batch.descent,
          lineGap: batch.lineGap,
        });
        if (metrics.has(id) && JSON.stringify(metrics.get(id)) !== JSON.stringify(m))
          fail("INVALID_WASM_RESPONSE", "immutable font metrics changed");
        metrics.set(id, m);
        if (this.#metrics.size >= 32 && !this.#metrics.has(id))
          this.#metrics.delete(this.#metrics.keys().next().value);
        this.#metrics.set(id, m);
        let copiedCommands = 0;
        for (const glyph of batch.glyphs) {
          copiedCommands += glyph.commands.length;
          const entry = { commands: glyph.commands.map((command) => Object.freeze([...command])) };
          retain(id, glyph.glyphId, entry);
          this.#cachePath(key(id, glyph.glyphId), entry);
        }
        // Keep validation and immutable snapshot copying in the SAME turn.
        // Otherwise a custom provider could mutate an admitted path while a
        // suspended copy still borrows it. Wire batches already cap this unit
        // at 65,536 commands; cooperate between, not inside, admitted batches.
        const pause = checkpoint(copiedCommands + batch.glyphs.length + 1);
        if (pause) await pause;
        if (!requested.length) break;
      }
    }
    let missingImages = 0;
    for (const plan of plans) {
      const pause = checkpoint();
      if (pause) await pause;
      if (plan.kind === "image") {
        if (plan.info.isResolved && resolveImage)
          plan.image = await read(resolveImage(plan.info, expected));
        if (plan.image == null) missingImages++;
      }
    }
    check();
    const baselines = new Map();
    let drawCommands = displayCommands;
    if (drawCommands > this.#limits.maxDrawCommands)
      fail("BUDGET_EXCEEDED", "Canvas path execution budget exceeded");
    for (const plan of plans) {
      const pause = checkpoint();
      if (pause) await pause;
      if (plan.kind !== "text") continue;
      const k = lineKey(plan), line = baselines.get(k) ?? { ascent: 0, descent: 0 };
      for (const id of plan.fontIds) {
        const m = metrics.get(id), scale = plan.size / m.unitsPerEm;
        line.ascent = Math.max(line.ascent, m.ascent * scale);
        line.descent = Math.max(line.descent, -m.descent * scale);
        const pause = checkpoint();
        if (pause) await pause;
      }
      baselines.set(k, line);
      for (const glyph of plan.glyphs) {
        drawCommands += outlines.get(key(glyph.fontId, glyph.glyphId)).commands.length;
        if (drawCommands > this.#limits.maxDrawCommands)
          fail("BUDGET_EXCEEDED", "Canvas path execution budget exceeded");
        const pause = checkpoint();
        if (pause) await pause;
      }
    }
    const stage = this.#factory(pixelsWide, pixelsHigh);
    if (
      stage === this.#canvas ||
      !stage ||
      stage.width !== pixelsWide ||
      stage.height !== pixelsHigh
    ) {
      fail("INVALID_OPTIONS", "canvasFactory must return a fresh correctly sized staging surface");
    }
    const context = stage.getContext("2d");
    if (!context) fail("CANVAS_UNAVAILABLE", "2D staging context is unavailable");
    context.fillStyle = this.#colors.background;
    context.fillRect(0, 0, pixelsWide, pixelsHigh);
    context.setTransform(pixelRatio, 0, 0, pixelRatio, -view.x * pixelRatio, -view.y * pixelRatio);
    context.fillStyle = this.#colors.selection;
    for (const area of selection) {
      context.fillRect(area.x, area.y, area.width, area.height);
      const pause = checkpoint();
      if (pause) await pause;
    }
    for (const plan of plans) {
      const pause = checkpoint();
      if (pause) await pause;
      context.save();
      context.beginPath();
      context.rect(plan.clip.x, plan.clip.y, plan.clip.width, plan.clip.height);
      context.clip();
      const color = Object.hasOwn(this.#colors, plan.color)
        ? this.#colors[plan.color]
        : this.#colors.text;
      context.fillStyle = (plan.kind === "path" || plan.kind === "text") && plan.fill !== null
        ? rgbaStyle(plan.fill)
        : color;
      context.strokeStyle = color;
      if (plan.kind === "text") {
        const line = baselines.get(lineKey(plan));
        const baseline = plan.baselineY ??
          (plan.bounds.y + (plan.bounds.height - line.ascent - line.descent) / 2 + line.ascent);
        for (const glyph of plan.glyphs) {
          const entry = outlines.get(key(glyph.fontId, glyph.glyphId)),
            m = metrics.get(glyph.fontId);
          context.save();
          context.translate(glyph.x, baseline - glyph.yOffset);
          context.scale(plan.size / m.unitsPerEm, -plan.size / m.unitsPerEm);
          // A single cached glyph can contain an entire wire batch of paths.
          // Yield inside its contour stream, not just between text items.
          for (const cost of drawPath(context, entry.commands)) {
            const pause = checkpoint(cost);
            if (pause) await pause;
          }
          context.fill("nonzero");
          context.restore();
        }
      } else if (plan.kind === "path") {
        for (const cost of drawPath(context, plan.commands)) {
          const pause = checkpoint(cost);
          if (pause) await pause;
        }
        if (plan.fill !== null || plan.stroke === null) context.fill("nonzero");
        if (plan.stroke !== null) {
          context.strokeStyle = rgbaStyle(plan.stroke.color);
          context.lineWidth = plan.stroke.width;
          context.lineCap = plan.stroke.cap;
          context.lineJoin = plan.stroke.join;
          context.miterLimit = plan.stroke.miterLimit;
          context.setLineDash(plan.stroke.dash);
          context.lineDashOffset = plan.stroke.dashOffset;
          context.stroke();
        }
      } else if (plan.kind === "vector") drawVector(context, plan);
      else if (plan.image != null)
        context.drawImage(
          plan.image,
          plan.bounds.x,
          plan.bounds.y,
          plan.bounds.width,
          plan.bounds.height,
        );
      else placeholder(context, plan.bounds, this.#colors.border);
      context.restore();
    }
    check();
    // No awaits between the final fence and publication. The renderer owns the
    // target context: resizing resets prior transforms/clips before a single blit.
    const target = this.#canvas.getContext("2d");
    if (!target) fail("CANVAS_UNAVAILABLE", "2D target context is unavailable");
    this.#presented = null; // A browser allocation/blit failure cannot leave a falsely valid token.
    this.#canvas.width = pixelsWide;
    this.#canvas.height = pixelsHigh;
    target.drawImage(stage, 0, 0);
    const frame = Object.freeze({
      ...expected,
      width,
      height,
      pixelRatio,
      scrollX: view.x,
      scrollY: view.y,
      totalBounds,
      totalItems: total,
      queryMode: indexed ? "indexed-viewport" : "snapshot",
      shapingProfile,
      scannedItems,
      receivedItems,
      visibleItems: plans.length,
      glyphs: glyphCount,
      missingImages,
    });
    this.#presented = { session, frame };
    return frame;
  }

  #cachePath(k, entry) {
    if (!this.#limits.maxCachedGlyphs || entry.commands.length > this.#limits.maxCachedCommands)
      return;
    const previous = this.#cache.get(k);
    if (previous) {
      this.#cachedCommands -= previous.commands.length;
      this.#cache.delete(k);
    }
    while (
      this.#cache.size >= this.#limits.maxCachedGlyphs ||
      this.#cachedCommands + entry.commands.length > this.#limits.maxCachedCommands
    ) {
      const first = this.#cache.keys().next().value;
      this.#cachedCommands -= this.#cache.get(first).commands.length;
      this.#cache.delete(first);
    }
    this.#cache.set(k, entry);
    this.#cachedCommands += entry.commands.length;
  }

  documentPoint(x, y) {
    const frame = this.frame;
    if (!frame) fail("NO_FRAME", "no successfully presented Canvas frame");
    number(x, "local x");
    number(y, "local y");
    if (x < 0 || y < 0 || x >= frame.width || y >= frame.height) return null;
    return Object.freeze({ x: x + frame.scrollX, y: y + frame.scrollY });
  }

  async hitTest(x, y) {
    const shown = this.#presented,
      point = this.documentPoint(x, y);
    if (!point) fail("INVALID_ARGUMENT", "point is outside the displayed viewport");
    const hit = await shown.session.hitTest(point.x, point.y, shown.frame);
    if (shown !== this.#presented) fail("STALE_LAYOUT", "Canvas frame changed during hit testing");
    return hit;
  }
}

function* textPlan(item, bounds, clip, glyphBudget, sourceHintBudget, positioned, sourceTextBudget) {
  const run = positioned ? capturePositionedRun(item, glyphBudget, sourceTextBudget) : item.fontRun;
  if (
    !run ||
    run.coordinateSpace !== "fragment-utf8-and-utf16" ||
    (positioned ? !["bundled", "system"].includes(run.fontOrigin) : run.fontOrigin !== "bundled") ||
    (positioned ? !["ltr", "rtl"].includes(run.direction) : run.direction !== "ltr") ||
    !Array.isArray(run.glyphs) ||
    !Array.isArray(run.clusters) ||
    run.glyphCount !== run.glyphs.length ||
    run.clusterCount !== run.clusters.length ||
    (run.clusters.length > run.glyphs.length &&
      !(run.clusters.length === 1 && run.glyphs.length === 0))
  ) {
    fail(
      "INVALID_WASM_RESPONSE",
      positioned ? "complete horizontal positioned glyph/cluster data is required"
        : "complete bundled LTR glyph/cluster data is required; request glyphs:true",
    );
  }
  if (run.glyphs.length > glyphBudget) fail("BUDGET_EXCEEDED", "too many visible glyphs");
  const bad = () => fail("INVALID_WASM_RESPONSE", "invalid positioned text data");
  const size = number(positioned ? dataField(item, "fontSize", bad) : item.fontSize, "font size", 1000000);
  if (size <= 0 || size !== run.fontSize) fail("INVALID_WASM_RESPONSE", "font sizes disagree");
  const primaryFontId = identity(run.fontId), fontIds = new Set([primaryFontId]);
  const color = item.colorRole;
  const badFill = () => fail("INVALID_WASM_RESPONSE", "invalid text fill");
  const rawFill = dataField(item, "fill", badFill);
  const fill = rawFill === undefined ? null : rgba(rawFill, badFill);
  const { baselineY, mathFallback } = textPlacement(positioned ? {
    baselineY: dataField(item, "baselineY", bad), mathFallback: dataField(item, "mathFallback", bad),
  } : item, bounds);
  if (positioned && baselineY === null)
    fail("INVALID_WASM_RESPONSE", "host-positioned text requires an explicit baseline");
  const totalAdvance = positioned ? number(run.totalAdvance, "total advance") : null;
  if (positioned && (totalAdvance < 0 || !equalAdvance(bounds.width, totalAdvance)))
    fail("INVALID_WASM_RESPONSE", "positioned text width differs from its run advance");
  const glyphs = new Array(run.glyphs.length);
  const plan = {
    kind: "text",
    bounds,
    clip,
    size,
    fontId: primaryFontId,
    fontIds,
    glyphs,
    color,
    fill,
    baselineY,
    mathFallback,
    sourceHintUnits: 0,
    sourceTextUnits: positioned ? run.text.length : 0,
  };
  if (run.clusters.length === 1 && glyphs.length === 0) {
    if (positioned) run.clusters[0] = capturePositionedCluster(run.clusters[0]);
    plan.sourceHintUnits = yield* sourceHintPlan(positioned ? run.text : item.text, run, bounds, primaryFontId, sourceHintBudget);
    return plan;
  }
  const rtl = run.direction === "rtl";
  let count = 0, sourceByteEnd = 0, sourceUtf16End = 0,
    glyphEdge = rtl ? glyphs.length : 0, visualEdge = rtl ? totalAdvance : 0;
  for (let index = 0; index < run.clusters.length; index++) {
    const cluster = positioned ? capturePositionedCluster(run.clusters[index]) : run.clusters[index],
      range = cluster?.glyphs;
    if (cluster?.index !== index || !Array.isArray(range) || range.length !== 2)
      fail("INVALID_WASM_RESPONSE", "invalid glyph cluster");
    const start = uint(range[0], "glyph range start", glyphs.length),
      end = uint(range[1], "glyph range end", glyphs.length);
    if (end <= start) fail("INVALID_WASM_RESPONSE", "empty/reversed glyph range");
    let x = number(cluster.xStart, "cluster x"),
      advance = 0;
    const right = number(cluster.xEnd, "cluster end");
    if (x < 0 || right < x) fail("INVALID_WASM_RESPONSE", "reversed cluster geometry");
    if (positioned) {
      if ((rtl ? end : start) !== glyphEdge || !equalAdvance(rtl ? right : x, visualEdge))
        fail("INVALID_WASM_RESPONSE", "positioned clusters do not follow their declared direction");
      glyphEdge = rtl ? start : end;
      visualEdge = rtl ? x : right;
      ({ sourceByteEnd, sourceUtf16End } = yield* positionedSourceCluster(
        run.text, cluster, sourceByteEnd, sourceUtf16End));
    }
    const id = identity(cluster.fontId);
    fontIds.add(id);
    for (let j = start; j < end; j++) {
      const glyph = positioned ? capturePositionedGlyph(run.glyphs[j]) : run.glyphs[j];
      if (glyphs[j] || glyph?.clusterIndex !== index || glyph.fontId !== id)
        fail("INVALID_WASM_RESPONSE", "glyph ownership mismatch");
      const step = number(glyph.xAdvance, "glyph advance"),
        yOffset = number(glyph.yOffset, "glyph y offset");
      if (positioned && step < 0)
        fail("INVALID_WASM_RESPONSE", "positioned glyph advances must be nonnegative");
      if (glyph.yAdvance !== 0)
        fail("UNSUPPORTED_DISPLAY_ITEM", "vertical glyph advances require vertical layout");
      glyphs[j] = {
        fontId: id,
        glyphId: uint(glyph.glyphId, "glyph ID", 65535),
        x: number(
          bounds.x + x + advance + number(glyph.xOffset, "glyph x offset"),
          "positioned glyph x",
        ),
        yOffset,
      };
      advance += step;
      count++;
      if (count % 128 === 0) yield 128;
    }
    if (!equalAdvance(right - x, advance))
      fail("INVALID_WASM_RESPONSE", "glyph advances disagree with cluster geometry");
  }
  if (count % 128) yield count % 128;
  if (count !== glyphs.length)
    fail("INVALID_WASM_RESPONSE", "glyphs are missing cluster ownership");
  if (positioned && (sourceUtf16End !== run.text.length || glyphEdge !== (rtl ? 0 : glyphs.length)
      || !equalAdvance(visualEdge, rtl ? 0 : totalAdvance)))
    fail("INVALID_WASM_RESPONSE", "positioned clusters do not cover the complete run");
  return plan;
}

function equalAdvance(a, b) {
  return Math.abs(a - b) <= 0.02 + Math.abs(b) * 0.00001;
}

// Capture bounded array membership and scalar metadata before cooperative
// source/glyph admission yields. Later borrowed objects still pass validation;
// already admitted geometry never reads mutable provider fields again.
function capturePositionedRun(item, glyphBudget, sourceTextBudget) {
  const bad = () => fail("INVALID_WASM_RESPONSE", "invalid positioned text data");
  const raw = dataField(item, "fontRun", bad), text = dataField(item, "text", bad);
  if (!raw || typeof raw !== "object" || Array.isArray(raw) || typeof text !== "string") bad();
  if (text.length > sourceTextBudget) fail("BUDGET_EXCEEDED", "positioned source text exceeds the frame budget");
  const run = { text };
  for (const name of ["coordinateSpace", "fontId", "fontSize", "direction", "fontOrigin",
    "totalAdvance", "glyphCount", "clusterCount"])
    run[name] = dataField(raw, name, bad);
  const glyphs = dataField(raw, "glyphs", bad), clusters = dataField(raw, "clusters", bad);
  if (!Array.isArray(glyphs) || !Array.isArray(clusters)) bad();
  if (glyphs.length > glyphBudget) fail("BUDGET_EXCEEDED", "too many visible glyphs");
  run.glyphs = dataArray(glyphs, glyphBudget, bad);
  run.clusters = dataArray(clusters, Math.max(glyphBudget, 1), bad);
  return run;
}

function capturePositionedCluster(raw) {
  const bad = () => fail("INVALID_WASM_RESPONSE", "invalid positioned source cluster");
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) bad();
  const cluster = {};
  for (const name of ["index", "xStart", "xEnd", "fontId"])
    cluster[name] = dataField(raw, name, bad);
  for (const name of ["bytes", "utf16", "glyphs"])
    cluster[name] = dataArray(dataField(raw, name, bad), 2, bad, 2);
  return cluster;
}

function capturePositionedGlyph(raw) {
  const bad = () => fail("INVALID_WASM_RESPONSE", "invalid positioned glyph");
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) bad();
  const glyph = {};
  for (const name of ["glyphId", "clusterIndex", "fontId", "xAdvance", "yAdvance", "xOffset", "yOffset"])
    glyph[name] = dataField(raw, name, bad);
  return glyph;
}

function* positionedSourceCluster(text, cluster, sourceByteEnd, sourceUtf16End) {
  const bad = () => fail("INVALID_WASM_RESPONSE", "positioned source clusters must cover exact Unicode boundaries");
  const [byteStart, byteEnd] = cluster.bytes, [start, end] = cluster.utf16;
  if (start !== sourceUtf16End || byteStart !== sourceByteEnd
      || !Number.isSafeInteger(end) || end <= start || end > text.length
      || !Number.isSafeInteger(byteEnd) || byteEnd <= byteStart || byteEnd > text.length * 3) bad();
  let bytes = byteStart, work = 0;
  for (let i = start; i < end; i++) {
    const unit = text.charCodeAt(i);
    if (unit >= 0xd800 && unit <= 0xdbff) {
      if (++i >= end) bad();
      const low = text.charCodeAt(i);
      if (!(low >= 0xdc00 && low <= 0xdfff)) bad();
      bytes += 4;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) bad();
    else bytes += unit < 0x80 ? 1 : unit < 0x800 ? 2 : 3;
    if (++work % 128 === 0) yield 128;
  }
  if (work % 128) yield work % 128;
  if (bytes !== byteEnd) bad();
  return { sourceByteEnd: byteEnd, sourceUtf16End: end };
}

// A hint-only fragment retains exact source coordinates without invented ink.
// This exception is narrower than host glyph admission: one complete source
// cluster, no glyphs, and only the two controls removed by prose projection.
function* sourceHintPlan(source, run, bounds, fontId, budget) {
  const invalid = () => fail("INVALID_WASM_RESPONSE", "invalid source-only break-hint cluster");
  if (typeof source !== "string" || source.length === 0) invalid();
  if (source.length > budget) fail("BUDGET_EXCEEDED", "too many source-only break hints");
  const cluster = run.clusters[0], bytes = cluster?.bytes,
    utf16 = cluster?.utf16, glyphs = cluster?.glyphs;
  if (cluster?.index !== 0 || cluster.fontId !== fontId
      || !Array.isArray(bytes) || bytes.length !== 2 || bytes[0] !== 0
      || !Number.isSafeInteger(bytes[1]) || bytes[1] <= 0
      || !Array.isArray(utf16) || utf16.length !== 2 || utf16[0] !== 0 || utf16[1] !== source.length
      || !Array.isArray(glyphs) || glyphs.length !== 2 || glyphs[0] !== 0 || glyphs[1] !== 0
      || cluster.xStart !== 0 || cluster.xEnd !== 0 || run.totalAdvance !== 0 || bounds.width !== 0)
    invalid();
  // Capture every borrowed scalar before the cooperative scan can yield.
  const expectedBytes = bytes[1], units = source.length;
  let actualBytes = 0;
  for (let i = 0; i < units; i++) {
    const value = source.charCodeAt(i);
    if (value === 0x00ad) actualBytes += 2;
    else if (value === 0x200b) actualBytes += 3;
    else invalid();
    if ((i + 1) % 128 === 0) yield 128;
  }
  if (units % 128) yield units % 128;
  if (actualBytes !== expectedBytes) invalid();
  return units;
}
// A mixed text/math line owns its actual baseline in native layout. Retain the
// old font-derived presentation policy only when that field is absent or null.
// Capture scalar metadata before text planning can yield to a custom provider.
function textPlacement(item, bounds) {
  const { baselineY: rawBaseline, mathFallback } = item;
  const baselineY = rawBaseline ?? null;
  if (baselineY !== null) {
    const bottom = bounds.y + bounds.height;
    const epsilon = 0.00001 + 4 * 2 ** -23 * Math.max(1, Math.abs(bounds.y), Math.abs(bottom));
    if (typeof baselineY !== "number" || !Number.isFinite(baselineY) || Math.abs(baselineY) > 1e12
        || baselineY < bounds.y - epsilon || baselineY > bottom + epsilon)
      fail("INVALID_WASM_RESPONSE", "text baseline is outside its line bounds");
  }
  if (mathFallback !== undefined) {
    if (typeof mathFallback !== "string" || !mathFallback.length || mathFallback.length > 320)
      fail("INVALID_WASM_RESPONSE", "invalid inline math fallback reason");
    let scalars = 0;
    for (let i = 0; i < mathFallback.length; i++) {
      const unit = mathFallback.charCodeAt(i);
      if (unit >= 0xd800 && unit <= 0xdbff) {
        const low = mathFallback.charCodeAt(++i);
        if (!(low >= 0xdc00 && low <= 0xdfff))
          fail("INVALID_WASM_RESPONSE", "invalid inline math fallback reason");
      } else if (unit >= 0xdc00 && unit <= 0xdfff)
        fail("INVALID_WASM_RESPONSE", "invalid inline math fallback reason");
      if (++scalars > 160) fail("INVALID_WASM_RESPONSE", "inline math fallback reason exceeds 160 characters");
    }
  }
  return { baselineY, mathFallback };
}
// New paint metadata is data-only and owned before any cooperative yield.
// Never invoke an accessor to learn a color, dash entry or stroke option.
function dataField(value, key, bad) {
  const descriptor = Object.getOwnPropertyDescriptor(value, key);
  if (descriptor === undefined) {
    if (key in value) bad();
    return undefined;
  }
  if (!Object.hasOwn(descriptor, "value")) bad();
  return descriptor.value;
}
function dataArray(value, maximum, bad, exact = null) {
  if (!Array.isArray(value)) bad();
  const length = dataField(value, "length", bad);
  if (!Number.isSafeInteger(length) || length < 0 || length > maximum
      || (exact !== null && length !== exact)) bad();
  if (Reflect.ownKeys(value).length !== length + 1) bad();
  const copied = new Array(length);
  for (let i = 0; i < length; i++) {
    const descriptor = Object.getOwnPropertyDescriptor(value, String(i));
    if (!descriptor || !Object.hasOwn(descriptor, "value")) bad();
    copied[i] = descriptor.value;
  }
  return copied;
}
function rgba(value, bad) {
  const copied = dataArray(value, 4, bad, 4);
  if (!copied.every(component => typeof component === "number" && Number.isFinite(component)
      && component >= 0 && component <= 1)) bad();
  return Object.freeze(copied);
}
function rgbaStyle(color) {
  return `rgba(${color[0] * 255},${color[1] * 255},${color[2] * 255},${color[3]})`;
}
function pathStroke(value, bad) {
  if (value === undefined || value === null) return null;
  if (typeof value !== "object" || Array.isArray(value)) bad();
  const names = ["color", "width", "dash", "dashOffset", "cap", "join", "miterLimit"];
  const keys = Reflect.ownKeys(value);
  if (keys.length !== names.length || keys.some(key => !names.includes(key))) bad();
  const color = rgba(dataField(value, "color", bad), bad),
    width = dataField(value, "width", bad),
    dash = dataArray(dataField(value, "dash", bad), 16, bad),
    dashOffset = dataField(value, "dashOffset", bad),
    cap = dataField(value, "cap", bad),
    join = dataField(value, "join", bad),
    miterLimit = dataField(value, "miterLimit", bad);
  const finite = (n, bound) => typeof n === "number" && Number.isFinite(n) && Math.abs(n) <= bound;
  if (!finite(width, 1e6) || width <= 0 || !finite(miterLimit, 1e6) || miterLimit < 1
      || !finite(dashOffset, 1e12) || !["butt", "round", "square"].includes(cap)
      || !["miter", "round", "bevel"].includes(join)
      || !dash.every(value => finite(value, 1e6) && value >= 0)
      || (dash.length && !dash.some(value => value > 0))) bad();
  return Object.freeze({ color, width, dash: Object.freeze(dash), dashOffset, cap, join, miterLimit });
}
// Native paths carry absolute coordinates and a conservative control hull,
// expanded by the same stroke halo as Rust. Filled contours stay closed;
// stroke-only paths can contain several nonempty open or closed subpaths.
// No SVG, CSS, font lookup or executable source is interpreted here.
function displayPathPlan(item, bounds, clip, remaining) {
  const bad = () => fail("INVALID_WASM_RESPONSE", "invalid display path");
  const input = dataField(item, "commands", bad),
    rawFill = dataField(item, "fill", bad),
    color = dataField(item, "colorRole", bad),
    stroke = pathStroke(dataField(item, "stroke", bad), bad);
  if (!Array.isArray(input) || !input.length || typeof color !== "string") bad();
  const count = input.length;
  if (count > MAX_DISPLAY_PATH_COMMANDS) bad();
  if (count > remaining) fail("BUDGET_EXCEEDED", "visible paths exceed frame budget");
  const fill = rawFill === null ? null : rgba(rawFill, bad);
  const filled = fill !== null || stroke === null;
  const halo = stroke === null ? 0 : stroke.width / 2
    * Math.max(stroke.join === "miter" ? stroke.miterLimit : 1,
      stroke.cap === "square" ? Math.SQRT2 : 1);
  const right = bounds.x + bounds.width, bottom = bounds.y + bounds.height;
  const epsilon = 0.00001 + 4 * 2 ** -23
    * Math.max(1, Math.abs(bounds.x), Math.abs(bounds.y), Math.abs(right), Math.abs(bottom));
  const commands = [];
  let open = false, drawn = false;
  for (let i = 0; i < count; i++) {
    const descriptor = Object.getOwnPropertyDescriptor(input, String(i));
    if (!descriptor || !Object.hasOwn(descriptor, "value")) bad();
    const raw = dataArray(descriptor.value, 7, bad);
    const op = raw[0];
    const size = op === "M" || op === "L" ? 3 : op === "Q" ? 5 : op === "C" ? 7 : op === "Z" ? 1 : 0;
    if (!size || raw.length !== size) bad();
    const command = [op];
    for (let j = 1; j < size; j += 2) {
      const x = raw[j], y = raw[j + 1];
      if (typeof x !== "number" || typeof y !== "number" || !Number.isFinite(x) || !Number.isFinite(y)
          || x - halo < bounds.x - epsilon || x + halo > right + epsilon
          || y - halo < bounds.y - epsilon || y + halo > bottom + epsilon) bad();
      command.push(x, y);
    }
    if (op === "M") {
      if (open && (filled || !drawn)) bad();
      open = true; drawn = false;
    } else {
      if (!open) bad();
      if (op === "Z") {
        if (!drawn) bad();
        open = false;
      } else drawn = true;
    }
    commands.push(Object.freeze(command));
  }
  if (open && (filled || !drawn)) bad();
  return { kind: "path", bounds, clip, commands, color, fill, stroke };
}
function* drawPath(context, commands) {
  let work = 0;
  context.beginPath();
  for (const [op, a, b, c, d, e, f] of commands) {
    if (op === "M") context.moveTo(a, b);
    else if (op === "L") context.lineTo(a, b);
    else if (op === "Q") context.quadraticCurveTo(a, b, c, d);
    else if (op === "C") context.bezierCurveTo(a, b, c, d, e, f);
    else context.closePath();
    if (++work === 128) { work = 0; yield 128; }
  }
  // Even an empty outline consumes a glyph draw and Canvas save/restore pair.
  yield work || 1;
}
function drawVector(context, plan) {
  const b = plan.bounds;
  if (plan.shape === "horizontal-rule" || plan.shape === "callout-accent-bar") {
    context.fillRect(b.x, b.y, b.width, b.height);
    return;
  }
  context.lineWidth = Math.max(0.5, plan.stroke);
  if (plan.shape === "table-border") {
    const inset = Math.min(context.lineWidth / 2, b.width / 2, b.height / 2);
    context.strokeRect(
      b.x + inset,
      b.y + inset,
      Math.max(0, b.width - 2 * inset),
      Math.max(0, b.height - 2 * inset),
    );
    return;
  }
  const size = Math.min(b.width, b.height),
    x = b.x,
    y = b.y + (b.height - size) / 2;
  if (plan.shape === "checkbox-outline")
    context.strokeRect(x + 1, y + 1, Math.max(0, size - 2), Math.max(0, size - 2));
  else {
    context.beginPath();
    context.moveTo(x + size * 0.2, y + size * 0.5);
    context.lineTo(x + size * 0.42, y + size * 0.72);
    context.lineTo(x + size * 0.82, y + size * 0.25);
    context.stroke();
  }
}
function placeholder(context, b, color) {
  context.strokeStyle = color;
  context.lineWidth = 1;
  context.strokeRect(b.x + 0.5, b.y + 0.5, Math.max(0, b.width - 1), Math.max(0, b.height - 1));
  context.beginPath();
  context.moveTo(b.x, b.y);
  context.lineTo(b.x + b.width, b.y + b.height);
  context.moveTo(b.x + b.width, b.y);
  context.lineTo(b.x, b.y + b.height);
  context.stroke();
}
