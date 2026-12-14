// Production Canvas consumption of independent cubic coordinates. Display
// runs, provider metrics and the recording surface are explicit test fixtures;
// native CFF decoding is covered separately by the fmd-font/SVG tests.
import test from "node:test";
import assert from "node:assert/strict";
import { FlowCanvasRenderer } from "./flow-canvas.js";
import { Session, Surface, text } from "./tests/flow_canvas_viewport_fixtures.mjs";
import { cubicBatch } from "./tests/flow_cubic_outline_fixture.mjs";

const size = { width: 100, height: 60 };
const code = expected => error => error.code === expected;
const curves = [
  ["bezierCurveTo", 497, -12, 613, 120, 613, 331],
  ["bezierCurveTo", 613, 540, 497, 668, 332, 668],
  ["bezierCurveTo", 167, 668, 52, 541, 52, 331],
  ["bezierCurveTo", 52, 120, 167, -12, 332, -12],
  ["bezierCurveTo", 215, 61, 138, 167, 138, 331],
  ["bezierCurveTo", 138, 494, 215, 595, 332, 595],
  ["bezierCurveTo", 449, 595, 526, 494, 526, 331],
  ["bezierCurveTo", 526, 167, 449, 61, 332, 61],
];
function surface(width, height) {
  const value = new Surface(width, height), context = value.context;
  value.context = new Proxy(context, { get(target, name) {
    return name === "bezierCurveTo" ? (...args) => value.log.push([name, ...args]) : target[name];
  } });
  return value;
}
function painter(t, limits) {
  const canvas = surface(100, 60), stages = [];
  const renderer = new FlowCanvasRenderer(canvas, {
    limits, canvasFactory(width, height) {
      const stage = surface(width, height); stages.push(stage); return stage;
    },
  });
  t.after(() => renderer.dispose());
  return { renderer, canvas, stages };
}
function provider(indexed = true, count = 2, fontId = "9007199254740993") {
  const session = new Session([text(4, 6, fontId, count)], indexed);
  const item = session.items[0];
  item.text = "O".repeat(count);
  item.baselineY = 22;
  for (const glyph of item.fontRun.glyphs) glyph.glyphId = 16;
  item.fontRun.glyphs[0].xOffset = 1.25;
  item.fontRun.glyphs[0].yOffset = 2.5;
  session.glyphOutlines = function (fontId, ids) {
    this.outlines.push([fontId, [...ids]]);
    this.lastOutlines = cubicBatch(fontId, ids);
    return this.lastOutlines;
  };
  return session;
}
const paintedCurves = stage => stage.log.filter(row => row[0] === "bezierCurveTo");

for (const indexed of [false, true])
  test("cubic providers preserve exact ink, placement and cache ownership through " +
    (indexed ? "viewport" : "snapshot") + " reads", async t => {
    const f = painter(t), session = provider(indexed);
    const frame = await f.renderer.render(session, size);
    assert.equal(frame.glyphs, 2);
    assert.deepEqual(session.outlines, [["9007199254740993", [16]]]);
    assert.deepEqual(paintedCurves(f.stages[0]), [...curves, ...curves]);
    assert.deepEqual(f.stages[0].log.filter(row => row[0] === "translate"),
      [["translate", 5.25, 19.5], ["translate", 14, 22]]);
    assert.deepEqual(f.stages[0].log.filter(row => row[0] === "scale"),
      [["scale", 0.01, -0.01], ["scale", 0.01, -0.01]]);
    assert.equal(f.stages[0].log.filter(row => row[0] === "closePath").length, 4);
    assert.deepEqual(f.stages[0].log.filter(row => row[0] === "fill"),
      [["fill", "nonzero"], ["fill", "nonzero"]]);
    assert.equal(f.stages[0].log.some(row => row[0] === "quadraticCurveTo"), false);
    assert.deepEqual(f.renderer.cacheStats, { glyphs: 1, commands: 12 });

    session.lastOutlines.glyphs[0].commands[1][1] = NaN;
    session.lastOutlines.glyphs[0].commands.pop();
    session.glyphOutlines = () => assert.fail("the admitted immutable paths must be cached");
    await f.renderer.render(session, size);
    assert.deepEqual(paintedCurves(f.stages[1]), [...curves, ...curves]);
  });

for (const [name, alter] of [
  ["nonfinite second control", glyph => { glyph.commands[1][3] = NaN; }],
  ["missing first control", glyph => { delete glyph.commands[1][2]; }],
  ["short cubic tuple", glyph => { glyph.commands[1].pop(); }],
  ["unclosed contour", glyph => { glyph.commands.pop(); }],
]) test("invalid cubic provider " + name + " preserves the complete prior frame", async t => {
  const f = painter(t);
  await f.renderer.render(provider(), size);
  const frame = f.renderer.frame, pixels = f.canvas.log.length;
  // A distinct immutable font identity forces admission instead of reusing
  // the already verified path cached for the previously displayed face.
  const broken = provider(true, 2, "7"), read = broken.glyphOutlines;
  broken.glyphOutlines = function (...args) {
    const batch = read.apply(this, args); alter(batch.glyphs[0]); return batch;
  };
  await assert.rejects(f.renderer.render(broken, size), code("INVALID_WASM_RESPONSE"));
  assert.deepEqual(broken.outlines, [["7", [16]]]);
  assert.equal(f.renderer.frame, frame);
  assert.equal(f.canvas.log.length, pixels);
  assert.equal(f.stages.length, 1);
});

for (const [limit, admitted] of [["maxFrameCommands", 12], ["maxDrawCommands", 24]])
  test("cubic curves obey " + limit + " for retained paths and repeated glyph draws", async t => {
    const rejected = painter(t, { [limit]: admitted - 1 });
    await assert.rejects(rejected.renderer.render(provider(), size), code("BUDGET_EXCEEDED"));
    assert.equal(rejected.stages.length, 0);
    const accepted = painter(t, { [limit]: admitted });
    await accepted.renderer.render(provider(), size);
    assert.deepEqual(paintedCurves(accepted.stages[0]), [...curves, ...curves]);
  });
