// Exact y-up control points for Source Sans 3's O (GID16), independently
// recorded with FontTools in tests/svg_cff_fonts_test.rs. These JS fixtures
// exercise consumers; no font decoder runs here. Metrics are synthetic.
export function cubicCommands() {
  return [
    ["M", 332, -12],
    ["C", 497, -12, 613, 120, 613, 331],
    ["C", 613, 540, 497, 668, 332, 668],
    ["C", 167, 668, 52, 541, 52, 331],
    ["C", 52, 120, 167, -12, 332, -12],
    ["Z"],
    ["M", 332, 61],
    ["C", 215, 61, 138, 167, 138, 331],
    ["C", 138, 494, 215, 595, 332, 595],
    ["C", 449, 595, 526, 494, 526, 331],
    ["C", 526, 167, 449, 61, 332, 61],
    ["Z"],
  ];
}

export function cubicBatch(fontId, ids) {
  return {
    schemaVersion: 1, fontId, unitsPerEm: 1000, ascent: 800, descent: -200, lineGap: 0,
    glyphs: ids.map(glyphId => ({ glyphId, commands: cubicCommands() })),
  };
}
