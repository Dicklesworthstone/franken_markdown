// Explicit replay gate, never a missing-fixture skip. Produce its JSON with:
// cargo run -p fmd-font --no-default-features --example flow_canvas_provider > /tmp/flow-bidi.json
// node wasm/flow_canvas_positioned_smoke.mjs /tmp/flow-bidi.json
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { Worker } from "node:worker_threads";
import { FlowCanvasRenderer, HOST_POSITIONED_HORIZONTAL_PROFILE } from "./flow-canvas.js";
import { Surface } from "./tests/flow_canvas_viewport_fixtures.mjs";
import { nativePositionedProvider } from "./tests/flow_positioned_fixture.mjs";

if (process.argv.length !== 3) throw new Error("usage: node wasm/flow_canvas_positioned_smoke.mjs <native-fixture.json>");
const bytes = await readFile(process.argv[2]);
assert(bytes.length <= 16 * 1024 * 1024, "native fixture exceeds 16 MiB");
const fixture = JSON.parse(bytes.toString("utf8"));
assert.equal(fixture.schema, "fmd-canvas-bidi-provider-v1");
assert.deepEqual(fixture.cases.map(value => value.base), ["ltr", "rtl"]);

function remoteProvider(entry, indexed) {
  const worker = new Worker(new URL("./tests/flow_positioned_worker_fixture.mjs", import.meta.url), {
    workerData: { fixture, entry, indexed },
  });
  let serial = 0;
  const pending = new Map();
  worker.on("message", ({ id, value, error }) => {
    const call = pending.get(id); if (!call) return;
    pending.delete(id); clearTimeout(call.timer);
    if (error) call.reject(Object.assign(new Error(error.message), { code: error.code }));
    else call.resolve(value);
  });
  worker.on("error", error => {
    for (const call of pending.values()) { clearTimeout(call.timer); call.reject(error); }
    pending.clear();
  });
  const session = { disposed: false, token: { revision: "1", layoutRevision: "1" },
    layoutOptions: entry.snapshot.options, supportsViewport: indexed };
  for (const method of ["snapshot", "viewport", "glyphOutlines", "hitTest"])
    session[method] = (...args) => new Promise((resolve, reject) => {
      const id = ++serial, timer = setTimeout(() => { pending.delete(id); reject(new Error("fixture worker timeout")); }, 5000);
      pending.set(id, { resolve, reject, timer }); worker.postMessage({ id, method, args });
    });
  return { session, close: () => worker.terminate() };
}

// Independent HarfBuzz reference IDs/placements from test-shaping, plus fixed
// original source coordinates. Expectations are not generated from the payload.
const expected = {
  ltr: { ids: [2, 7, 14, 21, 12, 6],
    translations: [[4, 22], [5.5, 17], [9, 22], [15.5, 17], [14, 22], [19, 22]],
    ranges: [[0, 3], [3, 9], [9, 11]], lineBytes: [3, 7, 9, 11], localBytes: [3, 4, 6, 2],
    selections: [[4, 6, 5, 20], [14, 6, 5, 20]] },
  rtl: { ids: [6, 14, 21, 12, 2, 7],
    translations: [[4, 22], [9, 22], [15.5, 17], [14, 22], [19, 22], [20.5, 17]],
    ranges: [[9, 11], [3, 9], [0, 3]], lineBytes: [11, 7, 9, 3], localBytes: [2, 4, 6, 3],
    selections: [[14, 6, 10, 20]] },
};
const results = [];
for (const entry of fixture.cases) {
  const fixed = expected[entry.base];
  assert.equal(entry.source, "a\u0301بَبfi");
  assert.equal(entry.snapshot.shapingProfile, HOST_POSITIONED_HORIZONTAL_PROFILE);
  assert.deepEqual(entry.snapshot.items.flatMap(item => item.fontRun.glyphs.map(glyph => glyph.glyphId)), fixed.ids);
  assert.deepEqual(entry.snapshot.items.map(item => [item.enclosingSourceSpan.startByte, item.enclosingSourceSpan.endByte]), fixed.ranges);
  assert.deepEqual(entry.hits.map(hit => hit.lineByteOffset), fixed.lineBytes);
  assert.deepEqual(entry.hits.map(hit => hit.response.hit.byteOffset), fixed.localBytes);
  for (const indexed of [false, true]) for (const remote of [false, true]) {
    const transport = remote ? remoteProvider(entry, indexed) : {
      session: nativePositionedProvider(fixture, entry, indexed), close: async () => {},
    };
    const before = structuredClone(entry), canvas = new Surface(), stages = [];
    const painter = new FlowCanvasRenderer(canvas, { canvasFactory(w, h) {
      const stage = new Surface(w, h); stages.push(stage); return stage;
    } });
    try {
      const frame = await painter.render(transport.session, { width: 100, height: 60, scrollX: 1.25,
        scrollY: 2.5, pixelRatio: 1.5, selection: entry.selection });
      assert.equal(frame.shapingProfile, HOST_POSITIONED_HORIZONTAL_PROFILE);
      assert.equal(frame.glyphs, 6);
      assert.deepEqual(stages[0].log.filter(row => row[0] === "translate").map(row => row.slice(1)), fixed.translations);
      assert.deepEqual(stages[0].log.filter(row => row[0] === "scale"), Array(6).fill(["scale", 0.01, -0.01]));
      assert.deepEqual(stages[0].log.filter(row => row[0] === "fillRect").slice(1).map(row => row.slice(1)), fixed.selections);
      assert.deepEqual(stages[0].log.filter(row => row[0] === "fill"), Array(6).fill(["fill", "nonzero"]));
      assert.deepEqual(stages[0].log.find(row => row[0] === "setTransform"), ["setTransform", 1.5, 0, 0, 1.5, -1.875, -3.75]);
      for (const hit of entry.hits) {
        const observed = await painter.hitTest(hit.x - 1.25, hit.y - 2.5);
        assert.deepEqual(observed, hit.response);
        assert.equal(observed.hit.enclosingSourceSpan.startByte + observed.hit.byteOffset, hit.lineByteOffset);
      }
      assert.deepEqual(entry, before);
      results.push({ base: entry.base, query: indexed ? "viewport" : "snapshot", transport: remote ? "worker" : "direct", glyphs: frame.glyphs, hitProbes: entry.hits.length });
    } finally { painter.dispose(); await transport.close(); }
  }
}
console.log(JSON.stringify({ status: "passed", evidence: "native-bidi-and-outlines-to-recording-canvas",
  fixtureSha256: createHash("sha256").update(bytes).digest("hex"), results }, null, 2));
