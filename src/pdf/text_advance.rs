//! Text advance of a PDF run in the units consumed by the painted content stream.

use super::{Faces, font_size_of, text_composition, text_positioning};

/// Advance in the PDF's own 1/1000-em font widths and TJ pair adjustments.
/// Avoid summing per-glyph millipoint truncation: that underestimates a long
/// row, especially after reducing its font size. Positioned mark runs already
/// paint exactly the quantized advances returned by their shared adapter.
pub(super) fn run_width(text: &str, slot: u8, size: f32, faces: &Faces) -> f32 {
    let face = faces.face(slot);
    if let Some(run) = text_positioning::prepare(face, text).run {
        return run.width(font_size_of(size)).to_points_f32();
    }
    // Tf uses the writer's fixed two-decimal formatting, including ties to even.
    let size = (f64::from(size) * 100.0).round_ties_even() / 100.0;
    let units = if text.is_ascii()
        && !text
            .bytes()
            .any(|byte| face.ascii_tables().lig_start[usize::from(byte)])
    {
        let tables = face.ascii_tables();
        let mut units = 0i64;
        for (index, &byte) in text.as_bytes().iter().enumerate() {
            units += i64::from(tables.advances[usize::from(byte)]);
            if let Some(&next) = text.as_bytes().get(index + 1) {
                units += i64::from(tables.kern[usize::from(byte) * 128 + usize::from(next)]);
            }
        }
        units
    } else {
        let text = text_composition::glyph_text(text, &face.font);
        let raw: Vec<_> = text.chars().map(|ch| face.glyph_index(ch)).collect();
        let glyphs = face.lig.substitute(&raw);
        let upm = i64::from(face.font.units_per_em.max(1));
        let mut units = 0i64;
        for (index, &glyph) in glyphs.iter().enumerate() {
            units += i64::from(face.glyph_advance_1000(glyph));
            if let Some(&next) = glyphs.get(index + 1) {
                units += i64::from(face.kern.pair(glyph, next)) * 1000 / upm;
            }
        }
        units
    };
    (units.max(0) as f64 * size / 1000.0) as f32
}
