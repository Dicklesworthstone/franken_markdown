//! Replayable native producer for the Canvas host-positioned provider contract.
//!
//! cargo run -p fmd-font --no-default-features --example flow_canvas_provider > /tmp/flow-bidi.json
//!
//! This original test face makes Latin ligatures and Arabic joining/mark
//! placement inspectable. The output contains real shaped runs, decoded glyph
//! outlines, and native hit/selection results. It is a provider example, not
//! evidence that the bundled Markdown Flow constructor accepts Arabic fonts.

use fmd_font::outline::Segment;
use fmd_font::text_run::bidi::BidiLine;
use fmd_font::{CaretAffinity, Direction, Font, FontId, FontOrigin, OwnedTextRun};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt::Write as _;
use std::io::Write as _;

const FACE: &[u8] = include_bytes!("../fonts/test-shaping/FmdShaping.ttf");
const SOURCE: &str = "a\u{301}بَبfi";
const FONT_SIZE: f32 = 10.0;
const LEFT: f32 = 4.0;
const TOP: f32 = 6.0;
const HEIGHT: f32 = 20.0;
const BASELINE: f32 = 22.0;

fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn direction(value: Direction) -> &'static str {
    match value {
        Direction::LeftToRight => "ltr",
        Direction::RightToLeft => "rtl",
    }
}

fn run_json(out: &mut String, run: &OwnedTextRun) -> std::fmt::Result {
    write!(
        out,
        "{{\"coordinateSpace\":\"fragment-utf8-and-utf16\",\"fontId\":\"{}\",\"fontSize\":{},\"direction\":\"{}\",\"fontOrigin\":\"bundled\",\"script\":{},\"language\":{},\"totalAdvance\":{},\"clusterCount\":{},\"glyphCount\":{},\"clusters\":[",
        run.context.font_id.0,
        run.context.font_size,
        direction(run.context.direction),
        quoted(&String::from_utf8_lossy(&run.context.script)),
        quoted(&String::from_utf8_lossy(&run.context.language)),
        run.total_advance,
        run.clusters.len(),
        run.glyphs.len(),
    )?;
    for (index, cluster) in run.clusters.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(
            out,
            "{{\"index\":{},\"bytes\":[{},{}],\"utf16\":[{},{}],\"glyphs\":[{},{}],\"xStart\":{},\"xEnd\":{},\"fontId\":\"{}\"}}",
            cluster.cluster_index,
            cluster.byte_range.start,
            cluster.byte_range.end,
            cluster.utf16_range.start,
            cluster.utf16_range.end,
            cluster.glyph_range.start,
            cluster.glyph_range.end,
            cluster.x_start,
            cluster.x_end,
            cluster.font_id.0,
        )?;
    }
    out.push_str("],\"glyphs\":[");
    for (index, glyph) in run.glyphs.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(
            out,
            "{{\"glyphId\":{},\"clusterIndex\":{},\"fontId\":\"{}\",\"xAdvance\":{},\"yAdvance\":{},\"xOffset\":{},\"yOffset\":{}}}",
            glyph.glyph_id,
            glyph.cluster_index,
            glyph.font_id.0,
            glyph.x_advance,
            glyph.y_advance,
            glyph.x_offset,
            glyph.y_offset,
        )?;
    }
    out.push_str("]}");
    Ok(())
}

fn case_json(
    out: &mut String,
    font: &Font,
    id: FontId,
    base: Direction,
    glyphs: &mut BTreeSet<u16>,
) -> Result<(), Box<dyn Error>> {
    let line = BidiLine::shape(font, SOURCE, base, id, FontOrigin::BundledFace, FONT_SIZE)?;
    write!(
        out,
        "{{\"base\":\"{}\",\"source\":{},\"snapshot\":{{\"schemaVersion\":1,\"revision\":\"1\",\"layoutRevision\":\"1\",\"shapingProfile\":\"host-positioned-horizontal-v1\",\"sourceMapping\":\"enclosing-block-bytes\",\"sourceLengthBytes\":{},\"sourceLengthUtf16\":{},\"pendingAssetCount\":0,\"readingNodeCount\":0,\"offset\":0,\"total\":{},\"nextOffset\":null,\"totalBounds\":{{\"x\":0,\"y\":0,\"width\":100,\"height\":40}},\"options\":{{\"viewportWidth\":100,\"bodySize\":10,\"codeSize\":10,\"lineHeight\":20}},\"cache\":{{\"hits\":\"0\",\"misses\":\"0\",\"evictions\":\"0\",\"retainedEntries\":0,\"retainedPayloadBytes\":0}},\"items\":[",
        direction(base),
        quoted(SOURCE),
        SOURCE.len(),
        SOURCE.encode_utf16().count(),
        line.visual_runs().len(),
    )?;
    for (index, part) in line.visual_runs().iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        glyphs.extend(part.run.glyphs.iter().map(|glyph| glyph.glyph_id));
        write!(
            out,
            "{{\"index\":{index},\"kind\":\"text\",\"bounds\":{{\"x\":{},\"y\":{TOP},\"width\":{},\"height\":{HEIGHT}}},\"enclosingSourceSpan\":{{\"startByte\":{},\"endByte\":{}}},\"text\":{},\"colorRole\":\"text\",\"fontSize\":{FONT_SIZE},\"baselineY\":{BASELINE},\"fontRun\":",
            LEFT + part.origin_x,
            part.run.total_advance,
            part.span.byte_range.start,
            part.span.byte_range.end,
            quoted(&part.run.logical_text),
        )?;
        run_json(out, &part.run)?;
        out.push('}');
    }
    out.push_str("]},\"selection\":{\"revision\":\"1\",\"layoutRevision\":\"1\",\"rectangles\":[");
    for (index, rect) in line.selection_rects(0..5, TOP, HEIGHT).iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(
            out,
            "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}",
            LEFT + rect.x,
            rect.y,
            rect.width,
            rect.height,
        )?;
    }
    out.push_str("]},\"hits\":[");
    let mut first = true;
    for (index, part) in line.visual_runs().iter().enumerate() {
        for cluster in &part.run.clusters {
            if !first {
                out.push(',');
            }
            first = false;
            let x = part.origin_x + (cluster.x_start + cluster.x_end) * 0.5;
            let hit = line.hit_test(x);
            let local = part.run.hit_test(x - part.origin_x);
            let affinity = match hit.caret.affinity {
                CaretAffinity::Leading => "leading",
                CaretAffinity::Trailing => "trailing",
            };
            write!(
                out,
                "{{\"x\":{},\"y\":{},\"lineByteOffset\":{},\"lineUtf16Offset\":{},\"response\":{{\"schemaVersion\":1,\"revision\":\"1\",\"layoutRevision\":\"1\",\"linkTarget\":null,\"hit\":{{\"itemIndex\":{index},\"enclosingSourceSpan\":{{\"startByte\":{},\"endByte\":{}}},\"coordinateSpace\":\"fragment-utf16\",\"byteOffset\":{},\"utf16Offset\":{},\"clusterIndex\":{},\"isExact\":{},\"visualX\":{},\"affinity\":\"{affinity}\"}}}}}}",
                LEFT + x,
                TOP + HEIGHT * 0.5,
                hit.caret.byte_offset,
                hit.caret.utf16_offset,
                part.span.byte_range.start,
                part.span.byte_range.end,
                local.caret.byte_offset,
                local.caret.utf16_offset,
                local.cluster_index,
                local.is_exact,
                LEFT + part.origin_x + local.caret.visual_x,
            )?;
        }
    }
    out.push_str("]}");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let font = Font::parse_static(FACE)?;
    let id = FontId::from_font_data(FACE);
    let mut out = String::from("{\"schema\":\"fmd-canvas-bidi-provider-v1\",\"cases\":[");
    let mut glyphs = BTreeSet::new();
    case_json(&mut out, &font, id, Direction::LeftToRight, &mut glyphs)?;
    out.push(',');
    case_json(&mut out, &font, id, Direction::RightToLeft, &mut glyphs)?;
    write!(
        out,
        "],\"outlines\":[{{\"schemaVersion\":1,\"fontId\":\"{}\",\"unitsPerEm\":{},\"ascent\":{},\"descent\":{},\"lineGap\":{},\"glyphs\":[",
        id.0, font.units_per_em, font.ascent, font.descent, font.line_gap,
    )?;
    for (index, glyph) in glyphs.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, "{{\"glyphId\":{glyph},\"commands\":[")?;
        let mut first = true;
        for contour in font.glyph_outline(*glyph)?.contours {
            if !first {
                out.push(',');
            }
            first = false;
            write!(out, "[\"M\",{},{}]", contour.start.x, contour.start.y)?;
            for segment in contour.segments {
                match segment {
                    Segment::Line { to } => write!(out, ",[\"L\",{},{}]", to.x, to.y)?,
                    Segment::Quad { ctrl, to } => {
                        write!(out, ",[\"Q\",{},{},{},{}]", ctrl.x, ctrl.y, to.x, to.y)?;
                    }
                }
            }
            out.push_str(",[\"Z\"]");
        }
        out.push_str("]}");
    }
    out.push_str("]}]}\n");
    std::io::stdout().lock().write_all(out.as_bytes())?;
    Ok(())
}
