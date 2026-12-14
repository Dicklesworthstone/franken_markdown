import test from "node:test";
import assert from "node:assert/strict";
import { FlowCanvasRenderer, HOST_POSITIONED_HORIZONTAL_PROFILE } from "./flow-canvas.js";
import { createFlowAdapter } from "./flow_session.mjs";
import { Session, Surface, text, deferred } from "./tests/flow_canvas_viewport_fixtures.mjs";
import { PositionedSession, rtlText, latinText } from "./tests/flow_positioned_fixture.mjs";

const size = { width: 100, height: 60 }, code = expected => error => error.code === expected;
function painter(t, limits) {
  const canvas = new Surface(), stages = [];
  const renderer = new FlowCanvasRenderer(canvas, { limits, canvasFactory(w, h) {
    const stage = new Surface(w, h); stages.push(stage); return stage;
  } });
  t.after(() => renderer.dispose());
  return { renderer, canvas, stages };
}
const translations = stage => stage.log.filter(row => row[0] === "translate");

for (const indexed of [false, true]) for (const origin of ["bundled", "system"])
  test(`host-positioned ${origin} RTL preserves visual glyph and mark order through ${indexed ? "viewport" : "snapshot"}`, async t => {
    const f = painter(t), s = new PositionedSession([rtlText(origin)], indexed);
    const before = structuredClone(s.items);
    const frame = await f.renderer.render(s, size);
    assert.equal(frame.shapingProfile, HOST_POSITIONED_HORIZONTAL_PROFILE);
    assert.equal(frame.glyphs, 3);
    assert.deepEqual(s.outlines, [["7", [14, 21, 12]]]);
    assert.deepEqual(translations(f.stages[0]), [["translate", 9, 22], ["translate", 15.5, 17], ["translate", 14, 22]]);
    assert.deepEqual(s.items, before);
    await f.renderer.render(s, size);
    assert.equal(s.outlines.length, 1);
    assert.deepEqual(translations(f.stages[1]), translations(f.stages[0]));
  });

test("host-positioned LTR retains supplementary and combining source without re-shaping", async t => {
  const f = painter(t), s = new PositionedSession([latinText("😀é\u0301")]);
  const before = structuredClone(s.items);
  await f.renderer.render(s, size);
  assert.deepEqual(translations(f.stages[0]), [["translate", 9, 22]]);
  assert.deepEqual(s.items, before);
});

for (const indexed of [false, true])
  test(`legacy ${indexed ? "viewport" : "snapshot"} cannot acquire RTL or system-font authority`, async t => {
    const f = painter(t);
    for (const item of [rtlText(), { ...latinText(), fontRun: { ...latinText().fontRun, fontOrigin: "system" } }]) {
      await assert.rejects(f.renderer.render(new Session([item], indexed), size), code("INVALID_WASM_RESPONSE"));
    }
    assert.equal(f.stages.length, 0);
  });

const corruptions = [
  ["missing baseline", i => { delete i.baselineY; }],
  ["null baseline", i => { i.baselineY = null; }],
  ["external baseline", i => { i.baselineY = 80; }],
  ["unknown direction", i => { i.fontRun.direction = "auto"; }],
  ["wrong directional order", i => { i.fontRun.direction = "ltr"; }],
  ["unknown font origin", i => { i.fontRun.fontOrigin = "discovered"; }],
  ["source gap", i => { i.fontRun.clusters[1].bytes[0] = 5; }],
  ["UTF-16 gap", i => { i.fontRun.clusters[1].utf16[0] = 3; }],
  ["scalar-interior UTF-8 edge", i => { i.fontRun.clusters[0].bytes[1] = 3; }],
  ["omitted logical source", i => { i.text += "ب"; }],
  ["unpaired surrogate", i => { i.text = "\ud800َب"; }],
  ["range accessor", i => { Object.defineProperty(i.fontRun.clusters[0], "bytes", { get() { assert.fail("must not call accessor"); } }); }],
  ["sparse cluster range", i => { delete i.fontRun.clusters[0].glyphs[0]; }],
  ["overlapping glyph ownership", i => { i.fontRun.clusters[1].glyphs = [0, 2]; }],
  ["wrong glyph cluster", i => { i.fontRun.glyphs[0].clusterIndex = 0; }],
  ["wrong font identity", i => { i.fontRun.glyphs[0].fontId = "8"; }],
  ["negative glyph advance", i => { i.fontRun.glyphs[1].xAdvance = -1; }],
  ["cluster gap", i => { i.fontRun.clusters[1].xEnd = 4; }],
  ["wrong run advance", i => { i.fontRun.totalAdvance = 12; }],
  ["wrong item width", i => { i.bounds.width = 12; }],
];
for (const [name, change] of corruptions)
  test(`invalid host ${name} preserves the previous complete frame`, async t => {
    const f = painter(t), good = new PositionedSession([rtlText()]);
    await f.renderer.render(good, size);
    const frame = f.renderer.frame, pixels = f.canvas.log.length;
    const item = rtlText(); change(item);
    // Avoid structuredClone's accessor invocation in this admission control.
    const bad = new PositionedSession([item], false);
    bad.snapshot = query => ({ schemaVersion: 1, ...bad.token, shapingProfile: HOST_POSITIONED_HORIZONTAL_PROFILE,
      totalBounds: bad.totalBounds, offset: query.offset, total: 1, nextOffset: null, items: bad.items });
    await assert.rejects(f.renderer.render(bad, size), code("INVALID_WASM_RESPONSE"));
    assert.equal(f.renderer.frame, frame); assert.equal(f.canvas.log.length, pixels);
    assert.equal(f.stages.length, 1);
  });

test("host UTF-16 boundaries cannot split a supplementary scalar", async t => {
  const f = painter(t), item = latinText("😀é");
  item.fontRun.clusters[0].utf16[1] = 1;
  await assert.rejects(f.renderer.render(new PositionedSession([item]), size), code("INVALID_WASM_RESPONSE"));
});

test("vertical glyph advances stay explicitly unsupported", async t => {
  const f = painter(t), item = rtlText(); item.fontRun.glyphs[0].yAdvance = 1;
  await assert.rejects(f.renderer.render(new PositionedSession([item]), size), code("UNSUPPORTED_DISPLAY_ITEM"));
});

test("host font IDs are isolated by provider and from bundled caches", async t => {
  const f = painter(t), a = new PositionedSession([latinText("a", "1")]),
    b = new PositionedSession([latinText("a", "1")]);
  const read = b.glyphOutlines;
  b.glyphOutlines = function (...args) { const result = read.apply(this, args); result.unitsPerEm = 20; return result; };
  await f.renderer.render(a, size); await f.renderer.render(a, size);
  assert.equal(a.outlines.length, 1);
  await f.renderer.render(b, size); assert.equal(b.outlines.length, 1);
  assert.deepEqual(f.stages[2].log.filter(row => row[0] === "scale"), [["scale", 0.5, -0.5]]);
  const legacy = new Session([text(0, 0, "1")]);
  await f.renderer.render(legacy, size); assert.equal(legacy.outlines.length, 1);
  await f.renderer.render(a, size); assert.equal(a.outlines.length, 2);
});

test("host source admission has a cumulative frame bound and remains interruptible", async t => {
  const accepted = painter(t, { maxSourceTextUnits: 6 });
  await accepted.renderer.render(new PositionedSession([rtlText(), rtlText()]), size);
  const refused = painter(t, { maxSourceTextUnits: 5 });
  await assert.rejects(refused.renderer.render(new PositionedSession([rtlText(), rtlText()]), size), code("BUDGET_EXCEEDED"));
  const f = painter(t), control = new AbortController();
  await f.renderer.render(new PositionedSession([rtlText()]), size);
  const before = f.renderer.frame, pixels = f.canvas.log.length;
  const s = new PositionedSession([latinText("x".repeat(50000))]);
  const timer = setTimeout(() => control.abort(), 0); t.after(() => clearTimeout(timer));
  await assert.rejects(f.renderer.render(s, { ...size, signal: control.signal }), code("ABORTED"));
  assert.equal(f.renderer.frame, before); assert.equal(f.canvas.log.length, pixels);
  assert.equal(s.disposed, false); assert.equal(s.outlines.length, 0);
});

test("clearing caches during a host outline request cannot relabel later cached paths as bundled", async t => {
  const f = painter(t), s = new PositionedSession([latinText("a", "1")]),
    started = deferred(), release = deferred(), read = s.glyphOutlines.bind(s);
  s.glyphOutlines = async (...args) => { started.resolve(); await release.promise;
    return { ...read(...args), unitsPerEm: 20 }; };
  const pending = f.renderer.render(s, size);
  await started.promise; f.renderer.clearCache(); release.resolve(); await pending;
  const item = text(0, 0, "1"); item.fontRun.glyphs[0].glyphId = 2;
  const legacy = new Session([item]);
  await f.renderer.render(legacy, size);
  assert.equal(legacy.outlines.length, 1);
  assert.deepEqual(f.stages[1].log.filter(row => row[0] === "scale"), [["scale", 1, -1]]);
});

test("admitted host source and geometry are captured before a cooperative yield", async t => {
  const f = painter(t), item = latinText("x".repeat(50000)), s = new PositionedSession([item], false);
  s.snapshot = query => ({ schemaVersion: 1, ...s.token, shapingProfile: HOST_POSITIONED_HORIZONTAL_PROFILE,
    totalBounds: s.totalBounds, offset: query.offset, total: 1, nextOffset: null, items: s.items });
  let changed = false;
  const timer = setTimeout(() => {
    changed = true;
    s.items[0].text = "\ud800"; s.items[0].baselineY = 900;
    item.fontRun.direction = "rtl"; item.fontRun.totalAdvance = 900;
    item.fontRun.clusters[0].bytes[1] = 1;
    item.fontRun.clusters[0].utf16[1] = 1;
    item.fontRun.clusters[0].xStart = 900;
    item.fontRun.glyphs = [];
  }, 0);
  t.after(() => clearTimeout(timer));
  await f.renderer.render(s, size);
  assert.equal(changed, true);
  assert.deepEqual(translations(f.stages[0]), [["translate", 9, 22]]);
});

test("positioned outlines still obey glyph and command budgets", async t => {
  for (const limits of [{ maxGlyphs: 2 }, { maxFrameCommands: 14 }, { maxDrawCommands: 14 }]) {
    const f = painter(t, limits);
    await assert.rejects(f.renderer.render(new PositionedSession([rtlText()]), size), code("BUDGET_EXCEEDED"));
    assert.equal(f.stages.length, 0);
  }
});

test("stale asynchronous host pages cannot replace the shown frame", async t => {
  const f = painter(t), s = new PositionedSession([rtlText()]);
  await f.renderer.render(s, size);
  const before = f.renderer.frame, gate = deferred(), read = s.viewport.bind(s);
  s.viewport = async query => { const page = read(query); await gate.promise; return page; };
  const pending = f.renderer.render(s, size); s.reflow(); gate.resolve();
  await assert.rejects(pending, code("STALE_LAYOUT")); assert.equal(f.renderer.frame, before);
});

for (const indexed of [false, true])
  test(`shaping profile cannot change between ${indexed ? "viewport" : "snapshot"} pages`, async t => {
    const f = painter(t), s = new PositionedSession(Array.from({ length: 257 }, () => latinText()), indexed);
    const method = indexed ? "viewport" : "snapshot", read = s[method].bind(s);
    s[method] = query => { const page = read(query); if ((query.offset ?? query.afterIndex) !== 0) page.shapingProfile = "bundled-simple-ltr"; return page; };
    await assert.rejects(f.renderer.render(s, size), code("INVALID_WASM_RESPONSE"));
    assert.equal(f.stages.length, 0);
  });

test("native direct viewport facade does not opt into the host provider profile", () => {
  const s = new PositionedSession([rtlText()]);
  const raw = { ...s.token, free() {}, viewportJson(revision, layoutRevision, x, y, width, height, afterIndex, limit) {
    return JSON.stringify(s.viewport({ viewport: { x, y, width, height }, afterIndex, limit }));
  } };
  const direct = createFlowAdapter(raw);
  assert.throws(() => direct.viewport({ viewport: { x: 0, y: 0, width: 100, height: 60 }, token: s.token }), code("INVALID_WASM_RESPONSE"));
  direct.dispose();
});
