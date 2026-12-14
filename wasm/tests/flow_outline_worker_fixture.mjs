// A real worker running the production facade/transport over a deliberately
// synthetic native outline provider. This is NOT proof of Rust/WASM decoding.
import { parentPort, workerData } from "node:worker_threads";
import { withGlyphOutlines } from "../flow_outlines.mjs";
import { FlowError } from "../flow_session.mjs";
import { installFlowWorker } from "../flow_worker_session.mjs";
import { cubicBatch } from "./flow_cubic_outline_fixture.mjs";

function alter(batch, mode) {
  if (mode === "font") batch.fontId = "42";
  else if (mode === "order") batch.glyphs.reverse();
  else if (mode === "short") batch.glyphs[0].commands[1].pop();
  else if (mode === "nonfinite") batch.glyphs[0].commands[1][3] = NaN;
  else if (mode === "sparse") delete batch.glyphs[0].commands[1][4];
  else if (mode === "unclosed") batch.glyphs[0].commands.pop();
  return batch;
}

const listeners = new Map();
const endpoint = {
  postMessage(value, transfer) {
    if (value.ok && value.value?.glyphs && workerData?.wireMode)
      alter(value.value, workerData.wireMode);
    parentPort.postMessage(value, transfer);
  },
  addEventListener(type, listener) {
    const adapted = (data) => listener({ data });
    listeners.set(listener, adapted);
    parentPort.on(type, adapted);
  },
  removeEventListener(type, listener) {
    parentPort.off(type, listeners.get(listener));
    listeners.delete(listener);
  },
};
installFlowWorker(endpoint, async (source, layout) => {
  const base = Object.freeze({
    disposed: false,
    token: { revision: "1", layoutRevision: "1" },
    layoutOptions: {
      viewportWidth: layout.viewportWidth,
      bodySize: layout.bodySize,
      codeSize: layout.codeSize,
      lineHeight: layout.lineHeight,
    },
    source,
    dispose() {},
  });
  function read(id, glyphs) {
    if (id === "0") throw new FlowError("UNKNOWN_FONT", "fixture unknown font");
    const value = workerData?.cubic ? cubicBatch(id, Array.from(glyphs)) : {
      schemaVersion: 1,
      fontId: id,
      unitsPerEm: 1000,
      ascent: 800,
      descent: -200,
      lineGap: 0,
      glyphs: Array.from(glyphs, (glyphId) => ({ glyphId, commands: [] })),
    };
    return workerData?.providerMode ? alter(value, workerData.providerMode) : value;
  }
  if (workerData?.providerMode)
    return Object.freeze({ ...base, glyphOutlines: read });
  return withGlyphOutlines(base, (id, glyphs) => JSON.stringify(read(id, glyphs)));
});
