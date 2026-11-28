// Shared source-side image ownership. Project I/O remains available without
// importing generated WASM, a worker or Canvas. No resources are persisted here.
import { FlowError } from "../flow_session.mjs";
import { createLocalImageSources, snapshotLocalImageSources } from "./local_image_sources.mjs";

const bindings = new WeakMap();
export function createFlowImageState() {
  let revision = 0;
  let current = Object.freeze({ revision, sources: createLocalImageSources([]), embedded: true });
  const listeners = new Set();
  function replace(sources, { embedded = current.embedded, expected } = {}) {
    if (expected !== undefined && expected !== current)
      throw new FlowError("STALE_PROJECT", "The image grant changed; no stored resources were installed.");
    if (typeof embedded !== "boolean")
      throw new FlowError("INVALID_OPTIONS", "Embedded image authorization must be boolean.");
    snapshotLocalImageSources(sources); // Validate an existing grant without reading bytes.
    if (sources === current.sources && embedded === current.embedded) return current;
    if (revision === Number.MAX_SAFE_INTEGER)
      throw new FlowError("BUDGET_EXCEEDED", "Image ownership revision exhausted.");
    current = Object.freeze({ revision: ++revision, sources, embedded });
    for (const listener of listeners) {
      try { listener(current); } catch { /* Observers cannot undo a new grant. */ }
    }
    return current;
  }
  return Object.freeze({
    get current() { return current; },
    replace,
    clearSelected() {
      return current.sources.count ? replace(createLocalImageSources([])) : current;
    },
    revoke() {
      return current.sources.count || current.embedded
        ? replace(createLocalImageSources([]), { embedded: false }) : current;
    },
    subscribe(listener) {
      if (typeof listener !== "function") throw new TypeError("An image ownership listener is required.");
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  });
}
export function getFlowImageState(sourceEditor) {
  if (!sourceEditor || !["object", "function"].includes(typeof sourceEditor))
    throw new TypeError("A source editor owner is required.");
  let state = bindings.get(sourceEditor);
  if (!state) { state = createFlowImageState(); bindings.set(sourceEditor, state); }
  return state;
}
