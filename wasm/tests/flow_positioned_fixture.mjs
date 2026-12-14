// Explicit provider fixtures. This hand-written run pins the existing HarfBuzz
// Arabic joining/mark reference; it does not execute a native shaper.
import { Session } from "./flow_canvas_viewport_fixtures.mjs";
import { HOST_POSITIONED_HORIZONTAL_PROFILE } from "../flow-canvas.js";

export function rtlText(fontOrigin = "bundled", fontId = "7") {
  return {
    kind: "text", text: "بَب", colorRole: "text", fontSize: 10, baselineY: 22,
    bounds: { x: 9, y: 6, width: 10, height: 20 },
    enclosingSourceSpan: { startByte: 3, endByte: 9 },
    fontRun: {
      coordinateSpace: "fragment-utf8-and-utf16", fontId, fontSize: 10,
      direction: "rtl", fontOrigin, script: "arab", language: "dflt",
      totalAdvance: 10, clusterCount: 2, glyphCount: 3,
      clusters: [
        { index: 0, bytes: [0, 4], utf16: [0, 2], glyphs: [1, 3], xStart: 5, xEnd: 10, fontId },
        { index: 1, bytes: [4, 6], utf16: [2, 3], glyphs: [0, 1], xStart: 0, xEnd: 5, fontId },
      ],
      glyphs: [
        { glyphId: 14, clusterIndex: 1, fontId, xAdvance: 5, yAdvance: 0, xOffset: 0, yOffset: 0 },
        { glyphId: 21, clusterIndex: 0, fontId, xAdvance: 0, yAdvance: 0, xOffset: 1.5, yOffset: 5 },
        { glyphId: 12, clusterIndex: 0, fontId, xAdvance: 5, yAdvance: 0, xOffset: 0, yOffset: 0 },
      ],
    },
  };
}

export function latinText(source = "😀é", fontId = "7") {
  const item = rtlText("bundled", fontId), units = source.length;
  item.text = source; item.bounds.width = 5;
  item.fontRun = { ...item.fontRun, direction: "ltr", script: "latn", totalAdvance: 5,
    glyphCount: 1, clusterCount: 1,
    clusters: [{ index: 0, bytes: [0, new TextEncoder().encode(source).length], utf16: [0, units],
      glyphs: [0, 1], xStart: 0, xEnd: 5, fontId }],
    glyphs: [{ glyphId: 2, clusterIndex: 0, fontId, xAdvance: 5, yAdvance: 0, xOffset: 0, yOffset: 0 }],
  };
  return item;
}

export class PositionedSession extends Session {
  profile = HOST_POSITIONED_HORIZONTAL_PROFILE;
  snapshot(query) { return { ...super.snapshot(query), shapingProfile: this.profile }; }
  viewport(query) { return { ...super.viewport(query), shapingProfile: this.profile }; }
  fontBytes() { throw new Error("Canvas must not discover or install provider fonts"); }
}

// Consume an explicitly supplied native example artifact. Only paging/RPC is
// adapted here: no substitute font decoder or shaper generates its geometry.
export function nativePositionedProvider(fixture, entry, indexed = true) {
  const session = new PositionedSession(structuredClone(entry.snapshot.items), indexed);
  session.token = { revision: entry.snapshot.revision, layoutRevision: entry.snapshot.layoutRevision };
  session.totalBounds = structuredClone(entry.snapshot.totalBounds);
  session.layoutOptions = { ...entry.snapshot.options };
  session.glyphOutlines = (fontId, ids) => {
    session.outlines.push([fontId, [...ids]]);
    const batch = fixture.outlines.find(value => value.fontId === fontId);
    if (!batch) throw new Error("native fixture has no requested font");
    return structuredClone({ ...batch, glyphs: ids.map(id => {
      const glyph = batch.glyphs.find(value => value.glyphId === id);
      if (!glyph) throw new Error("native fixture has no requested glyph");
      return glyph;
    }) });
  };
  session.hitTest = (x, y, token) => {
    session.hits.push({ x, y, token });
    const hit = entry.hits.find(value => value.x === x && value.y === y);
    if (!hit) throw new Error("native fixture has no requested hit");
    return structuredClone(hit.response);
  };
  return session;
}
