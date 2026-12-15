//! Clean-room TrueType / OpenType font reader.
//!
//! Parses the sfnt table directory plus the metric, character-map, outline, and
//! layout tables we need to lay out and embed text: `head` (units per em),
//! `maxp` (glyph count), `hhea`/`hmtx` (vertical metrics + advance widths),
//! `cmap` (character → glyph, formats 4 and 12), `glyf`/`loca` (TrueType
//! outlines for subsetting), legacy `kern` format-0 pair kerning, focused GPOS
//! pair positioning, GSUB standard ligatures, and optional `fvar`/`avar` font
//! variation axes (named instances + clamped axis mapping). Latin-first,
//! zero-dependency, and free of `unsafe`/`unwrap`/`panic` — every read is
//! bounds-checked.
//!
//! Additive strict subset APIs also support name-keyed and CID-keyed CFF1 with explicit
//! embedding metadata; see [`cff`]. [`shaping`] provides bounded Latin/Arabic
//! shaping with UTF-8 source clusters and typed unsupported/malformed errors.
//! Existing renderer shaping and TrueType subset output remain unchanged.
//!
//! Factored out of `franken_markdown`'s `src/text.rs` into this standalone
//! `fmd-font` workspace crate so the wider Franken suite can consume the
//! font subsystem directly (franken_manim's Scribe is the first external
//! consumer). The [`outline`] module is the piece added with the factoring:
//! a decoder from `glyf` point data to quadratic-Bézier contours with
//! phantom-point-correct metrics.
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

#[cfg(feature = "bundled-faces")]
pub mod bundled;
pub mod cff;
pub mod collection;
mod gvar;
pub mod macos;
pub mod native_route;
pub mod outline;
pub mod raster;
pub mod shaping;
mod subset;
pub mod text_run;
mod variation_metrics;
pub use collection::{
    CollectionError, CollectionErrorKind, collection_face_count, extract_collection_face,
};
pub use macos::{
    DEFAULT_MAC_CONTEXT_BUDGET, MAX_MAC_RASTER_BYTES, MAX_MAC_RASTER_DIMENSION, MacBridgeDriver,
    MacFontAdapter, MacFontAdapterConfig, MacFontAdapterError, RawCoreGraphicsRaster,
    RawCoreTextGlyph, RawCoreTextLine, SimulatedMacBridge,
};
pub use native_route::{
    FallbackFace, NativeShapingError, NativeShapingRequest, NativeShapingRoute, PlatformRunGlyph,
    PlatformShapedOutput, ShapingRouteCapabilities, ShapingRouteKind, SimulatedFallbackRule,
    SimulatedNativeRoute, assemble_platform_run,
};
pub use shaping::Direction;
pub use subset::{EmbeddingFormat, Subset, SubsetError, SubsetErrorKind};
pub use text_run::{
    CaretAffinity, CaretPosition, FontId, FontOrigin, HitTestResult, OwnedTextRun, RunGlyph,
    SelectionRect, TextCluster, TextRunContext, TextRunMetrics, byte_to_utf16, utf16_to_byte,
};

/// Tiny OFL variable-font fixture (one glyph, `wght` 100..=900, gvar peak
/// +50 x on point 0). Host-font / CLI / WASM tests use this; it is not a
/// design face. ASCII `U+0020..=U+007E` map to glyph 0.
#[must_use]
pub fn variable_triangle_fixture() -> Vec<u8> {
    gvar::variable_triangle_fixture()
}

/// Hard ceiling on how many glyphs a single OpenType layout structure may
/// enumerate. A font cannot contain more than 65 536 glyphs, so a well-formed
/// Coverage / ligature / pair table never exceeds this. It bounds the work an
/// untrusted host font can drive: without it, a tiny malicious table (aliased
/// offsets or a 6-byte range claiming 65 536 ids) amplifies into billions of
/// iterations or gigabytes of retained state — a CPU-hang / OOM-kill DoS.
const MAX_LAYOUT_GLYPHS: usize = 65_536;

/// Aggregate traversal and retained-entry ceiling for one OpenType layout
/// table. Per-structure glyph limits alone do not bound aliased offsets:
/// every retained ligature component and expanded coverage entry consumes
/// this shared budget before allocation.
const MAX_LAYOUT_WORK: usize = 1_048_576;

struct LayoutBudget {
    remaining: usize,
    exhausted: bool,
}

impl LayoutBudget {
    fn new() -> Self {
        Self {
            remaining: MAX_LAYOUT_WORK,
            exhausted: false,
        }
    }

    fn spend(&mut self, amount: usize) -> Option<()> {
        if self.exhausted {
            return None;
        }
        if let Some(remaining) = self.remaining.checked_sub(amount) {
            self.remaining = remaining;
            Some(())
        } else {
            self.exhaust()
        }
    }

    fn exhaust(&mut self) -> Option<()> {
        self.remaining = 0;
        self.exhausted = true;
        None
    }

    fn exhausted(&self) -> bool {
        self.exhausted
    }
}

/// Collect selected feature lookups in their first source order. All offsets
/// are relative to this layout-table slice, never to the complete font. Both
/// feature aliases and lookup membership use bounded ordered sets rather than
/// repeated linear scans. Malformed records retain the tolerant reader's
/// established behavior; exhausting the shared budget refuses the full table.
fn collect_layout_lookups(
    d: &[u8],
    feature_tag: &[u8; 4],
    budget: &mut LayoutBudget,
) -> Option<(usize, Vec<u16>)> {
    budget.spend(1)?;
    let feature_list = usize::from(be_u16_at(d, 0, 6)?);
    let lookup_list = usize::from(be_u16_at(d, 0, 8)?);
    let feature_count = usize::from(be_u16(d, feature_list)?);
    let mut seen_features = std::collections::BTreeSet::new();
    let mut seen_indices = std::collections::BTreeSet::new();
    let mut lookup_indices = Vec::new();
    for i in 0..feature_count {
        budget.spend(1)?;
        let rec = off_mul(off(feature_list, 2)?, i, 6)?;
        let Some(tag) = bytes_at(d, rec, 4) else {
            break;
        };
        if tag != feature_tag {
            continue;
        }
        let Some(feature_offset) = be_u16_at(d, rec, 4) else {
            continue;
        };
        let Some(feature) = off(feature_list, usize::from(feature_offset)) else {
            continue;
        };
        if !seen_features.insert(feature) {
            continue;
        }
        let Some(count) = be_u16_at(d, feature, 2) else {
            continue;
        };
        for j in 0..usize::from(count) {
            budget.spend(1)?;
            let Some(index) = off_mul(off(feature, 4)?, j, 2).and_then(|slot| be_u16(d, slot))
            else {
                // Later slots cannot become readable after this contiguous
                // lookup-index array has reached the table boundary.
                break;
            };
            if seen_indices.insert(index) {
                lookup_indices.push(index);
            }
        }
    }
    Some((lookup_list, lookup_indices))
}

/// Alias of the layout ceiling used specifically for Coverage-table expansion.
const MAX_COVERAGE_GLYPHS: usize = MAX_LAYOUT_GLYPHS;
/// Sentinel in the dense glyph remap returned by
/// [`Font::subset_glyphs_with_lookup`]: `lookup[old] == MISSING_GLYPH_REMAP`
/// means glyph `old` is not part of the subset (glyph 0, `.notdef`, is always
/// kept and always remaps to 0).
pub const MISSING_GLYPH_REMAP: u16 = u16::MAX;

/// OpenType variable fonts almost never exceed a handful of axes (`wght`,
/// `wdth`, `opsz`, …). A hostile `fvar` can claim 65 535 axes at 20 bytes
/// each; this cap bounds the retained `Vec` and the walk.
const MAX_VARIATION_AXES: usize = 64;
/// Named instances are a short designer-authored list. Cap the walk so a
/// huge `instanceCount` cannot hang the parser.
const MAX_NAMED_INSTANCES: usize = 256;
/// `avar` segment maps are piecewise-linear; a few dozen knots is generous.
const MAX_AVAR_MAPS: usize = 64;
/// Per-axis `avar` maps: `None` means identity for that axis.
type AvarAxisMaps = Vec<Option<Vec<(f32, f32)>>>;

#[derive(Debug, Clone)]
struct Cmap4Segment {
    start: u16,
    end: u16,
    id_delta: u16,
    id_range_offset: u16,
    id_range_offset_pos: usize,
}

#[derive(Debug, Clone)]
struct Cmap4Cache {
    segments: Vec<Cmap4Segment>,
    sorted_by_end: bool,
}

/// Format 12 stores fixed-width, big-endian sequential mapping groups.
/// Keep only a checked range into the original bytes, never a second copy
/// or a dense expansion over the Unicode repertoire.
#[derive(Debug, Clone)]
struct Cmap12Index {
    groups: std::ops::Range<usize>,
    ordered: bool,
}

impl Cmap12Index {
    fn parse(data: &[u8], base: usize, cmap_end: usize) -> Option<Self> {
        let table = data.get(base..cmap_end.min(data.len()))?;
        let length = be_u32(table, 4)? as usize;
        let sub = table.get(..length.min(table.len()))?;
        let requested = be_u32(sub, 12)? as usize;
        // As in the legacy reader, a truncated tail does not invalidate
        // complete preceding groups. Never follow a count into another table.
        let available = sub.get(16..)?.len() / 12;
        let count = requested.min(available);
        // Even a map with one group per codepoint cannot exceed this.
        if count > 0x11_0000 {
            return None;
        }
        let start = off(base, 16)?;
        let groups = start..off_mul(start, count, 12)?;
        let mut previous = None;
        let ordered = data
            .get(groups.clone())?
            .as_chunks::<12>()
            .0
            .iter()
            .all(|g| {
                let first = u32::from_be_bytes([g[0], g[1], g[2], g[3]]);
                let last = u32::from_be_bytes([g[4], g[5], g[6], g[7]]);
                let valid = first <= last && previous.is_none_or(|end| end < first);
                previous = Some(last);
                valid
            });
        Some(Self { groups, ordered })
    }

    fn lookup(&self, data: &[u8], cp: u32) -> Option<u16> {
        let groups = data.get(self.groups.clone())?.as_chunks::<12>().0;
        // Comparing big-endian keys in place avoids per-character parsing
        // of every unrelated group, including the 256 Latin-1 cache probes.
        let key = cp.to_be_bytes();
        let group = if self.ordered {
            let index = groups.partition_point(|g| g[4..8] < key[..]);
            groups.get(index).filter(|g| g[..4] <= key[..])
        } else {
            // Out-of-order or overlapping groups must retain source-order
            // first-match semantics, never enter the binary search.
            groups
                .iter()
                .find(|g| g[..4] <= key[..] && key[..] <= g[4..8])
        }?;
        let first = be_u32(group, 0)?;
        let gid = be_u32(group, 8)?.checked_add(cp - first)?;
        Some((gid & 0xffff) as u16)
    }
}

/// A parsed font with owned or borrowed static backing bytes.
///
/// [`Self::parse`] takes ownership of a byte vector; cloning that font also
/// clones its bytes. [`Self::parse_static`] borrows immutable bytes for the
/// lifetime of the program; clones share those bytes without copying them.
#[derive(Debug, Clone)]
pub struct Font {
    data: Cow<'static, [u8]>,
    /// Font design units per em (the coordinate scale; advances are in these).
    pub units_per_em: u16,
    /// Number of glyphs in the font.
    pub num_glyphs: u16,
    /// Typographic ascender (design units).
    pub ascent: i16,
    /// Typographic descender (design units, usually negative).
    pub descent: i16,
    /// Recommended extra line gap (design units).
    pub line_gap: i16,
    num_h_metrics: u16,
    hmtx_off: usize,
    cmap_off: usize,
    cmap_format: u16,
    cmap4_cache: Option<Cmap4Cache>,
    cmap12_index: Option<Cmap12Index>,
    /// `(offset, length)` of the `glyf` table, when the font has TrueType
    /// outlines. Absent for CFF/OpenType (`OTTO`) fonts.
    glyf: Option<(usize, usize)>,
    /// Offset of the `loca` table (glyph offsets into `glyf`).
    loca_off: Option<usize>,
    /// True when `loca` uses the 32-bit (long) offset format.
    loca_long: bool,
    /// `(pair_record_offset, pair_count)` for a legacy `kern` format-0 table.
    kern0: Option<(usize, u16)>,
    /// Optional OpenType variations (`fvar` + optional `avar`). Absent for
    /// static faces and for fonts whose variation tables fail validation.
    variation: Option<FontVariation>,
    /// Validated CFF directories contain offsets, never borrowed pointers.
    /// Parsed clones share them even when their owned font bytes are copied.
    cff_directory: OnceLock<Result<Arc<cff::Directory>, SubsetError>>,
    latin1_glyphs: [u16; 256],
    latin1_advances_1000: [u32; 256],
}

/// One `fvar` variation axis (`wght`, `wdth`, `opsz`, …).
///
/// Values are in the axis's user space (the same units as `fvar` `minValue` /
/// `defaultValue` / `maxValue`, typically 1.0-based design coordinates such as
/// CSS `font-weight` 100–900).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VariationAxis {
    /// Four-byte axis tag, e.g. `*b"wght"`.
    pub tag: [u8; 4],
    /// Inclusive lower bound of the axis.
    pub min: f32,
    /// Default (uninstanced) location.
    pub default: f32,
    /// Inclusive upper bound of the axis.
    pub max: f32,
    /// Axis flags from `fvar` (bit 0 = hidden axis).
    pub flags: u16,
    /// Name table ID for the axis's display name.
    pub name_id: u16,
}

/// User-space `(min, default, max)` for one variation axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisBounds {
    /// Inclusive lower bound.
    pub min: f32,
    /// Default location.
    pub default: f32,
    /// Inclusive upper bound.
    pub max: f32,
}

/// One named instance from `fvar` (a designer-authored location in axis space).
#[derive(Debug, Clone, PartialEq)]
pub struct NamedInstance {
    /// Name table ID for the instance subfamily name (e.g. "Bold").
    pub subfamily_name_id: u16,
    /// Instance flags from `fvar`.
    pub flags: u16,
    /// Per-axis coordinates in user space, parallel to [`Font::axes`].
    pub coordinates: Vec<f32>,
    /// Optional PostScript name ID when `instanceSize` includes it.
    pub postscript_name_id: Option<u16>,
}

#[derive(Debug, Clone)]
struct FontVariation {
    axes: Vec<VariationAxis>,
    instances: Vec<NamedInstance>,
    /// Per-axis `avar` maps of `(from, to)` in normalized `[-1, 1]` space.
    /// `None` means identity mapping for that axis.
    avar: AvarAxisMaps,
}

/// Why a font failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// Not a recognized sfnt (`0x00010000`, `true`, or `OTTO`).
    BadMagic,
    /// A required table was absent.
    MissingTable(&'static str),
    /// The file ended before a required field could be read.
    Truncated,
    /// No usable Unicode `cmap` subtable (format 4 or 12) was found.
    NoUnicodeCmap,
}

impl core::fmt::Display for FontError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadMagic => write!(f, "not a TrueType/OpenType font"),
            Self::MissingTable(t) => write!(f, "missing required font table: {t}"),
            Self::Truncated => write!(f, "font data is truncated"),
            Self::NoUnicodeCmap => write!(f, "no usable Unicode cmap (format 4/12)"),
        }
    }
}

impl std::error::Error for FontError {}

pub(crate) fn be_u16(d: &[u8], o: usize) -> Option<u16> {
    let bytes = d.get(o..o.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}
pub(crate) fn be_i16(d: &[u8], o: usize) -> Option<i16> {
    be_u16(d, o).map(|v| v as i16)
}
pub(crate) fn be_u32(d: &[u8], o: usize) -> Option<u32> {
    let bytes = d.get(o..o.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn be_i32(d: &[u8], o: usize) -> Option<i32> {
    be_u32(d, o).map(|v| v as i32)
}

/// OpenType `Fixed` (16.16) → `f32`.
fn fixed_16_16(v: i32) -> f32 {
    (f64::from(v) / 65536.0) as f32
}

/// OpenType `F2DOT14` → `f32` in (approximately) `[-2, 2)`.
fn f2dot14(v: i16) -> f32 {
    f32::from(v) / 16384.0
}

pub(crate) fn off(base: usize, delta: usize) -> Option<usize> {
    base.checked_add(delta)
}

pub(crate) fn off_mul(base: usize, index: usize, stride: usize) -> Option<usize> {
    base.checked_add(index.checked_mul(stride)?)
}

fn be_u16_at(d: &[u8], base: usize, delta: usize) -> Option<u16> {
    be_u16(d, off(base, delta)?)
}

fn be_u32_at(d: &[u8], base: usize, delta: usize) -> Option<u32> {
    be_u32(d, off(base, delta)?)
}

fn bytes_at(d: &[u8], base: usize, len: usize) -> Option<&[u8]> {
    d.get(base..off(base, len)?)
}

/// Write a big-endian `u16` at `off` into a mutable buffer, bounds-checked.
fn write_u16(d: &mut [u8], off: usize, v: u16) -> Option<()> {
    let b = v.to_be_bytes();
    let dst = d.get_mut(off..off.checked_add(2)?)?;
    dst.copy_from_slice(&b);
    Some(())
}

/// Write a big-endian `u32` at `off` into a mutable buffer, bounds-checked.
pub(crate) fn write_u32(d: &mut [u8], off: usize, v: u32) -> Option<()> {
    let b = v.to_be_bytes();
    let dst = d.get_mut(off..off.checked_add(4)?)?;
    dst.copy_from_slice(&b);
    Some(())
}

pub(crate) fn table_checksum(d: &[u8]) -> u32 {
    let mut sum: u32 = 0;
    let (chunks16, rest16) = d.as_chunks::<16>();
    for c in chunks16 {
        let w0 = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        let w1 = u32::from_be_bytes([c[4], c[5], c[6], c[7]]);
        let w2 = u32::from_be_bytes([c[8], c[9], c[10], c[11]]);
        let w3 = u32::from_be_bytes([c[12], c[13], c[14], c[15]]);
        sum = sum
            .wrapping_add(w0)
            .wrapping_add(w1)
            .wrapping_add(w2)
            .wrapping_add(w3);
    }
    let (chunks4, rem) = rest16.as_chunks::<4>();
    for c in chunks4 {
        sum = sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
    }
    if !rem.is_empty() {
        let mut buf = [0u8; 4];
        buf[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(buf));
    }
    sum
}

fn find_table(d: &[u8], tag: &[u8; 4]) -> Option<usize> {
    find_table_full(d, tag).map(|(off, _)| off)
}

/// Locate a table by tag, returning `(offset, length)`.
pub(crate) fn find_table_full(d: &[u8], tag: &[u8; 4]) -> Option<(usize, usize)> {
    let num_tables = be_u16(d, 4)? as usize;
    for i in 0..num_tables {
        let rec = off_mul(12, i, 16)?;
        if bytes_at(d, rec, 4)? == tag {
            return Some((
                be_u32_at(d, rec, 8)? as usize,
                be_u32_at(d, rec, 12)? as usize,
            ));
        }
    }
    None
}

/// Locate a legacy TrueType `kern` v0 format-0 horizontal pair table.
fn find_kern0(d: &[u8]) -> Option<(usize, u16)> {
    let (kern, kern_len) = find_table_full(d, b"kern")?;
    let table_end = kern.checked_add(kern_len)?;
    let version = be_u16(d, kern)?;
    let n_tables = be_u16_at(d, kern, 2)? as usize;
    if version != 0 {
        return None;
    }

    let mut sub = off(kern, 4)?;
    for _ in 0..n_tables {
        if sub.checked_add(6)? > table_end {
            return None;
        }
        let length = be_u16_at(d, sub, 2)? as usize;
        let coverage = be_u16_at(d, sub, 4)?;
        let format = coverage >> 8;
        let horizontal = coverage & 0x0001 != 0;
        let minimum = coverage & 0x0002 != 0;
        let pairs = off(sub, 14)?;
        if format == 0 && horizontal && !minimum && length >= 14 {
            let sub_end = sub.checked_add(length)?;
            if sub_end > table_end {
                return None;
            }
            let n_pairs = be_u16_at(d, sub, 6)?;
            let bytes_needed = (n_pairs as usize).checked_mul(6)?;
            if pairs.checked_add(bytes_needed)? <= sub_end {
                return Some((pairs, n_pairs));
            }
            return None;
        }
        if length == 0 {
            return None;
        }
        sub = sub.checked_add(length)?;
    }
    None
}

/// Parse an optional `fvar` table. Returns `None` on truncation, version
/// mismatch, or a structurally hostile header; a well-formed static font
/// simply has no `fvar`.
fn parse_fvar(d: &[u8], table_off: usize, table_len: usize) -> Option<FontVariation> {
    let table_end = table_off.checked_add(table_len)?;
    if table_off.checked_add(16)? > table_end {
        return None;
    }
    let major = be_u16(d, table_off)?;
    if major != 1 {
        return None;
    }
    let axes_array_offset = be_u16_at(d, table_off, 4)? as usize;
    let axis_count = be_u16_at(d, table_off, 8)? as usize;
    let axis_size = be_u16_at(d, table_off, 10)? as usize;
    let instance_count = be_u16_at(d, table_off, 12)? as usize;
    let instance_size = be_u16_at(d, table_off, 14)? as usize;
    if axis_size < 20 {
        return None;
    }
    let n_axes = axis_count.min(MAX_VARIATION_AXES);
    let axes_off = off(table_off, axes_array_offset)?;
    let axes_bytes = n_axes.checked_mul(axis_size)?;
    if axes_off.checked_add(axes_bytes)? > table_end {
        return None;
    }

    let mut axes = Vec::with_capacity(n_axes);
    for i in 0..n_axes {
        let rec = off_mul(axes_off, i, axis_size)?;
        let tag_bytes = bytes_at(d, rec, 4)?;
        let mut tag = [0u8; 4];
        tag.copy_from_slice(tag_bytes);
        let min = fixed_16_16(be_i32(d, off(rec, 4)?)?);
        let default = fixed_16_16(be_i32(d, off(rec, 8)?)?);
        let max = fixed_16_16(be_i32(d, off(rec, 12)?)?);
        let flags = be_u16_at(d, rec, 16)?;
        let name_id = be_u16_at(d, rec, 18)?;
        axes.push(VariationAxis {
            tag,
            min,
            default,
            max,
            flags,
            name_id,
        });
    }

    let n_inst = instance_count.min(MAX_NAMED_INSTANCES);
    let coord_bytes = n_axes.checked_mul(4)?;
    let min_inst_size = 4usize.checked_add(coord_bytes)?;
    let mut instances = Vec::new();
    if instance_size >= min_inst_size {
        let inst_off = off(axes_off, axes_bytes)?;
        let inst_bytes = n_inst.checked_mul(instance_size)?;
        if inst_off.checked_add(inst_bytes)? <= table_end {
            let has_ps_name = instance_size >= min_inst_size.saturating_add(2);
            for i in 0..n_inst {
                let rec = off_mul(inst_off, i, instance_size)?;
                let subfamily_name_id = be_u16(d, rec)?;
                let flags = be_u16_at(d, rec, 2)?;
                let mut coordinates = Vec::with_capacity(n_axes);
                let mut ok = true;
                for a in 0..n_axes {
                    let Some(coord) = off(rec, 4)
                        .and_then(|base| off_mul(base, a, 4))
                        .and_then(|o| be_i32(d, o))
                    else {
                        ok = false;
                        break;
                    };
                    coordinates.push(fixed_16_16(coord));
                }
                if !ok {
                    continue;
                }
                let postscript_name_id = if has_ps_name {
                    be_u16_at(d, rec, min_inst_size)
                } else {
                    None
                };
                instances.push(NamedInstance {
                    subfamily_name_id,
                    flags,
                    coordinates,
                    postscript_name_id,
                });
            }
        }
    }

    let avar = vec![None; axes.len()];
    Some(FontVariation {
        axes,
        instances,
        avar,
    })
}

/// Overlay `avar` segment maps onto a parsed `fvar`. Axis count must match
/// the (already-capped) `fvar` axis count; otherwise `avar` is ignored.
fn parse_avar(d: &[u8], table_off: usize, table_len: usize, n_axes: usize) -> Option<AvarAxisMaps> {
    let table_end = table_off.checked_add(table_len)?;
    if table_off.checked_add(8)? > table_end {
        return None;
    }
    let major = be_u16(d, table_off)?;
    if major != 1 {
        return None;
    }
    let axis_count = be_u16_at(d, table_off, 6)? as usize;
    if axis_count != n_axes {
        return None;
    }
    let mut maps = Vec::with_capacity(n_axes);
    let mut cursor = off(table_off, 8)?;
    for _ in 0..n_axes {
        if cursor.checked_add(2)? > table_end {
            return None;
        }
        let count = be_u16(d, cursor)? as usize;
        cursor = off(cursor, 2)?;
        let n = count.min(MAX_AVAR_MAPS);
        let bytes = n.checked_mul(4)?;
        if cursor.checked_add(bytes)? > table_end {
            return None;
        }
        let mut segs = Vec::with_capacity(n);
        for i in 0..n {
            let rec = off_mul(cursor, i, 4)?;
            let from = f2dot14(be_i16(d, rec)?);
            let to = f2dot14(be_i16_at(d, rec, 2)?);
            segs.push((from, to));
        }
        // Skip any claimed-but-capped remainder so the next axis stays aligned.
        let claimed = count.checked_mul(4)?;
        cursor = off(cursor, claimed)?;
        if segs.len() < 2 {
            maps.push(None);
            continue;
        }
        // Piecewise lookup needs non-decreasing `from`. Drop the axis map
        // rather than inventing a sort that would hide a broken table.
        let sorted = segs.windows(2).all(|w| w[0].0 <= w[1].0);
        maps.push(if sorted { Some(segs) } else { None });
    }
    Some(maps)
}

fn be_i16_at(d: &[u8], base: usize, delta: usize) -> Option<i16> {
    be_i16(d, off(base, delta)?)
}

/// Map a normalized `[-1, 1]` coordinate through an `avar` segment list.
fn avar_map(maps: &[(f32, f32)], x: f32) -> f32 {
    let Some(first) = maps.first() else {
        return x;
    };
    if x <= first.0 {
        return first.1;
    }
    let Some(last) = maps.last() else {
        return x;
    };
    if x >= last.0 {
        return last.1;
    }
    for pair in maps.windows(2) {
        let (from0, to0) = pair[0];
        let (from1, to1) = pair[1];
        if x <= from1 {
            let span = from1 - from0;
            if span == 0.0 {
                return to0;
            }
            let t = (x - from0) / span;
            return to0 + t * (to1 - to0);
        }
    }
    last.1
}

/// User-space value → normalized `[-1, 1]`, clamped to `[min, max]`.
/// Inverted `min`/`max` (hostile tables) are ordered before clamping so
/// `f32::clamp` cannot panic.
fn normalize_user(user: f32, axis: &VariationAxis) -> f32 {
    let lo = axis.min.min(axis.max);
    let hi = axis.min.max(axis.max);
    let user = if user < lo {
        lo
    } else if user > hi {
        hi
    } else {
        user
    };
    let default = if axis.default < lo {
        lo
    } else if axis.default > hi {
        hi
    } else {
        axis.default
    };
    if user < default {
        let span = default - lo;
        if span == 0.0 {
            0.0
        } else {
            (user - default) / span
        }
    } else if user > default {
        let span = hi - default;
        if span == 0.0 {
            0.0
        } else {
            (user - default) / span
        }
    } else {
        0.0
    }
}

impl Font {
    /// Parse a font, taking ownership of its raw bytes without copying them.
    ///
    /// Use [`Self::parse_static`] for an `include_bytes!` blob or another
    /// immutable byte slice that lives for the lifetime of the program.
    ///
    /// # Errors
    /// Returns a [`FontError`] for a non-sfnt file, a missing required table, a
    /// truncated file, or the absence of a usable Unicode `cmap`.
    pub fn parse(data: Vec<u8>) -> Result<Self, FontError> {
        Self::parse_backing(Cow::Owned(data))
    }

    /// Parse a font without copying its immutable static backing bytes.
    ///
    /// The parser still owns its derived metrics and lookup tables. Cloning
    /// this font copies those tables but continues to borrow the same bytes.
    /// Subsetting and variable-font instancing produce independent owned
    /// output; they never modify the borrowed source.
    ///
    /// # Errors
    /// Returns the same [`FontError`] values as [`Self::parse`].
    pub fn parse_static(data: &'static [u8]) -> Result<Self, FontError> {
        Self::parse_backing(Cow::Borrowed(data))
    }

    fn parse_backing(data: Cow<'static, [u8]>) -> Result<Self, FontError> {
        let d = data.as_ref();
        let magic = be_u32(d, 0).ok_or(FontError::Truncated)?;
        // 0x00010000 = TrueType outlines; "true"; "OTTO" = CFF/OpenType.
        if magic != 0x0001_0000 && magic != 0x7472_7565 && magic != 0x4F54_544F {
            return Err(FontError::BadMagic);
        }

        let head = find_table(d, b"head").ok_or(FontError::MissingTable("head"))?;
        let maxp = find_table(d, b"maxp").ok_or(FontError::MissingTable("maxp"))?;
        let hhea = find_table(d, b"hhea").ok_or(FontError::MissingTable("hhea"))?;
        let hmtx = find_table(d, b"hmtx").ok_or(FontError::MissingTable("hmtx"))?;
        let (cmap, cmap_len) =
            find_table_full(d, b"cmap").ok_or(FontError::MissingTable("cmap"))?;

        let units_per_em =
            be_u16(d, off(head, 18).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;
        let num_glyphs =
            be_u16(d, off(maxp, 4).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;
        let ascent =
            be_i16(d, off(hhea, 4).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;
        let descent =
            be_i16(d, off(hhea, 6).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;
        let line_gap =
            be_i16(d, off(hhea, 8).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;
        let num_h_metrics =
            be_u16(d, off(hhea, 34).ok_or(FontError::Truncated)?).ok_or(FontError::Truncated)?;

        let (cmap_off, cmap_format) = select_cmap(d, cmap).ok_or(FontError::NoUnicodeCmap)?;
        let cmap4_cache = if cmap_format == 4 {
            parse_cmap4_cache(d, cmap_off)
        } else {
            None
        };
        let cmap12_index = if cmap_format == 12 {
            Cmap12Index::parse(d, cmap_off, cmap.saturating_add(cmap_len))
        } else {
            None
        };

        // Outline tables are optional: present for TrueType (glyf) fonts, absent
        // for CFF/OpenType. Their absence is not an error here.
        let loca_long = off(head, 50)
            .and_then(|offset| be_i16(d, offset))
            .unwrap_or(0)
            != 0;
        let loca_off = find_table(d, b"loca");
        let glyf = find_table_full(d, b"glyf");
        let kern0 = find_kern0(d);
        let mut variation =
            find_table_full(d, b"fvar").and_then(|(off, len)| parse_fvar(d, off, len));
        if let Some(var) = variation.as_mut()
            && let Some(avar) = find_table_full(d, b"avar")
                .and_then(|(off, len)| parse_avar(d, off, len, var.axes.len()))
        {
            var.avar = avar;
        }

        let mut font = Self {
            data,
            units_per_em,
            num_glyphs,
            ascent,
            descent,
            line_gap,
            num_h_metrics,
            hmtx_off: hmtx,
            cmap_off,
            cmap_format,
            cmap4_cache,
            cmap12_index,
            glyf,
            loca_off,
            loca_long,
            kern0,
            variation,
            cff_directory: OnceLock::new(),
            latin1_glyphs: [0; 256],
            latin1_advances_1000: [0; 256],
        };
        for b in 0..256 {
            let gid = match font.cmap_format {
                4 => font.cmap4_lookup(b as u32).unwrap_or(0),
                12 => font.cmap12_lookup(b as u32).unwrap_or(0),
                _ => 0,
            };
            font.latin1_glyphs[b] = gid;
        }
        if font.units_per_em > 0 {
            for b in 0..256 {
                let gid = font.latin1_glyphs[b];
                let aw = font.advance_width(gid) as u32;
                font.latin1_advances_1000[b] = aw * 1000 / font.units_per_em as u32;
            }
        }
        Ok(font)
    }

    /// True when the font carries TrueType (`glyf`) outlines we can read/subset.
    #[must_use]
    pub fn has_glyf_outlines(&self) -> bool {
        self.glyf.is_some() && self.loca_off.is_some()
    }

    /// Variation axes from `fvar`, in table order. Empty for static fonts.
    #[must_use]
    pub fn axes(&self) -> &[VariationAxis] {
        self.variation
            .as_ref()
            .map(|v| v.axes.as_slice())
            .unwrap_or(&[])
    }

    /// Named instances from `fvar`. Empty when the table is absent or has none.
    #[must_use]
    pub fn named_instances(&self) -> &[NamedInstance] {
        self.variation
            .as_ref()
            .map(|v| v.instances.as_slice())
            .unwrap_or(&[])
    }

    /// User-space `(min, default, max)` for the axis whose tag is `tag`.
    #[must_use]
    pub fn instance_bounds(&self, tag: [u8; 4]) -> Option<AxisBounds> {
        self.axes()
            .iter()
            .find(|a| a.tag == tag)
            .map(|a| AxisBounds {
                min: a.min,
                default: a.default,
                max: a.max,
            })
    }

    /// Clamp `user` to the axis bounds, normalize to `[-1, 1]`, then apply
    /// `avar` (identity when the table is absent or that axis has no maps).
    ///
    /// Values below `min` and above `max` map to the corresponding endpoints
    /// (`-1` / `+1` after identity `avar`).
    #[must_use]
    pub fn normalized_axis(&self, tag: [u8; 4], user: f32) -> Option<f32> {
        let var = self.variation.as_ref()?;
        let (idx, axis) = var.axes.iter().enumerate().find(|(_, a)| a.tag == tag)?;
        let mut n = normalize_user(user, axis);
        if let Some(maps) = var.avar.get(idx).and_then(|m| m.as_ref()) {
            n = avar_map(maps, n);
        }
        Some(n)
    }

    /// Instance this face at CSS `font-weight` `weight` on the `wght` axis.
    ///
    /// Applies `gvar` tuple deltas (including empty-glyph phantom points),
    /// `HVAR` horizontal metrics, and `MVAR` font-wide metrics. Returns a
    /// **static** TrueType font with frozen outlines and recomputed bounds;
    /// `fvar`/`avar`/`gvar`/`HVAR`/`MVAR` are removed. `None` when the font
    /// has no `wght` axis, no TrueType outlines, or metric tables are malformed,
    /// unrepresentable, or exceed the bounded variation work allowance.
    ///
    /// The same `weight` twice yields identical bytes.
    #[must_use]
    pub fn instance(&self, weight: f32) -> Option<Font> {
        crate::gvar::instance_font(self, weight)
    }

    /// Current sfnt bytes. After [`Self::instance`], this is the static
    /// instanced face (`fvar`/`avar`/`gvar` dropped).
    #[must_use]
    pub fn as_sfnt(&self) -> &[u8] {
        &self.data
    }

    pub(crate) fn raw_bytes(&self) -> &[u8] {
        self.as_sfnt()
    }

    /// The `[start, end)` byte range of glyph `gid` within the `glyf` table.
    /// Returns `None` if the font has no `glyf`/`loca`, or `Some((s, s))` for an
    /// empty glyph (e.g. space).
    fn glyph_range(&self, gid: u16) -> Option<(usize, usize)> {
        let loca = self.loca_off?;
        let (glyf_off, glyf_len) = self.glyf?;
        let i = gid as usize;
        let (start, end) = if self.loca_long {
            (
                be_u32(&self.data, off_mul(loca, i, 4)?)? as usize,
                be_u32(&self.data, off_mul(loca, i.checked_add(1)?, 4)?)? as usize,
            )
        } else {
            // Short loca stores offsets / 2.
            (
                be_u16(&self.data, off_mul(loca, i, 2)?)? as usize * 2,
                be_u16(&self.data, off_mul(loca, i.checked_add(1)?, 2)?)? as usize * 2,
            )
        };
        if end < start || end > glyf_len {
            return None;
        }
        Some((off(glyf_off, start)?, off(glyf_off, end)?))
    }

    /// Raw `glyf` bytes for glyph `gid` (for subset embedding), or `None`.
    /// An empty (zero-length) glyph yields `Some(&[])`.
    #[must_use]
    pub fn glyph_data(&self, gid: u16) -> Option<&[u8]> {
        let (s, e) = self.glyph_range(gid)?;
        self.data.get(s..e)
    }

    /// Declared font bounding box `[xMin, yMin, xMax, yMax]` (design units)
    /// from the sfnt `head` table. This does not decode or validate outlines.
    /// Strict CFF subsets regenerate it from the included glyphs' ink bounds.
    #[must_use]
    pub fn font_bbox(&self) -> Option<[i16; 4]> {
        let (start, len) = find_table_full(&self.data, b"head")?;
        let head = self.data.get(start..start.checked_add(len)?)?;
        Some([
            be_i16(head, 36)?,
            be_i16(head, 38)?,
            be_i16(head, 40)?,
            be_i16(head, 42)?,
        ])
    }

    /// Glyph bounding box `[xMin, yMin, xMax, yMax]` (design units), or `None`
    /// for an empty glyph / unreadable or unsupported outlines.
    ///
    /// TrueType uses the stored `glyf` bounding box. CFF1 bounds include cubic
    /// curve extrema, rounded outward to integer design units. Use
    /// [`Self::cff_glyph_bbox`] to distinguish an empty CFF glyph from a decode
    /// error or bounds that cannot be represented as `i16`.
    #[must_use]
    pub fn glyph_bbox(&self, gid: u16) -> Option<[i16; 4]> {
        if !self.has_glyf_outlines() {
            return self.cff_glyph_bbox(gid).ok().flatten();
        }
        let (s, e) = self.glyph_range(gid)?;
        if e <= s {
            return None; // empty glyph (no contours)
        }
        Some([
            be_i16(&self.data, off(s, 2)?)?,
            be_i16(&self.data, off(s, 4)?)?,
            be_i16(&self.data, off(s, 6)?)?,
            be_i16(&self.data, off(s, 8)?)?,
        ])
    }

    /// True when glyph `gid` is a composite (built from component glyphs).
    #[must_use]
    pub fn is_composite(&self, gid: u16) -> bool {
        match self.glyph_range(gid) {
            Some((s, e)) if e > s => be_i16(&self.data, s).is_some_and(|n| n < 0),
            _ => false,
        }
    }

    /// Component glyph ids referenced by a composite glyph (for transitive
    /// subsetting). Empty for simple or empty glyphs.
    #[must_use]
    pub fn glyph_components(&self, gid: u16) -> Vec<u16> {
        const ARG_WORDS: u16 = 0x0001;
        const WE_HAVE_SCALE: u16 = 0x0008;
        const MORE: u16 = 0x0020;
        const X_Y_SCALE: u16 = 0x0040;
        const TWO_BY_TWO: u16 = 0x0080;

        let mut out = Vec::new();
        let Some((s, e)) = self.glyph_range(gid) else {
            return out;
        };
        if e <= s || be_i16(&self.data, s).is_none_or(|n| n >= 0) {
            return out;
        }
        let Some(mut p) = off(s, 10) else {
            return out;
        };
        while let Some(component_record_end) = off(p, 4) {
            if component_record_end > e {
                break;
            }
            let Some(flags) = be_u16(&self.data, p) else {
                break;
            };
            let Some(comp) = off(p, 2).and_then(|offset| be_u16(&self.data, offset)) else {
                break;
            };
            let mut step = 4usize + if flags & ARG_WORDS != 0 { 4 } else { 2 };
            step += if flags & WE_HAVE_SCALE != 0 {
                2
            } else if flags & X_Y_SCALE != 0 {
                4
            } else if flags & TWO_BY_TWO != 0 {
                8
            } else {
                0
            };
            let Some(next) = off(p, step) else {
                break;
            };
            if next > e {
                break;
            }
            out.push(comp);
            p = next;
            if flags & MORE == 0 || p >= e {
                break;
            }
        }
        out
    }

    /// The advance width of glyph `gid` in design units. Glyphs past the
    /// `hmtx` metric run share the last advance (monospaced trailing run).
    #[must_use]
    pub fn advance_width(&self, gid: u16) -> u16 {
        let last = self.num_h_metrics.saturating_sub(1);
        let idx = gid.min(last) as usize;
        off_mul(self.hmtx_off, idx, 4)
            .and_then(|offset| be_u16(&self.data, offset))
            .unwrap_or(0)
    }

    /// The left side bearing of glyph `gid` in design units. Glyphs past the
    /// long-metric run share the last advance but keep their own trailing LSB.
    #[must_use]
    pub fn left_side_bearing(&self, gid: u16) -> i16 {
        if self.num_h_metrics == 0 {
            return 0;
        }
        let gid = gid as usize;
        let num_h_metrics = self.num_h_metrics as usize;
        let offset = if gid < num_h_metrics {
            off_mul(self.hmtx_off, gid, 4).and_then(|base| off(base, 2))
        } else {
            off_mul(self.hmtx_off, num_h_metrics, 4)
                .and_then(|base| off_mul(base, gid - num_h_metrics, 2))
        };
        offset
            .and_then(|offset| be_i16(&self.data, offset))
            .unwrap_or(0)
    }

    /// The glyph id for a character, or `0` (`.notdef`) if unmapped.
    #[must_use]
    #[inline(always)]
    pub fn glyph_index(&self, ch: char) -> u16 {
        let cp = ch as u32;
        if cp < 256 {
            return self.latin1_glyphs[cp as usize];
        }
        match self.cmap_format {
            4 => self.cmap4_lookup(cp).unwrap_or(0),
            12 => self.cmap12_lookup(cp).unwrap_or(0),
            _ => 0,
        }
    }

    /// Advance width of `ch` in 1/1000 em (PDF text-space units). An unmapped
    /// `ch` resolves to glyph 0 (`.notdef`) and reserves that glyph's advance
    /// (so a tofu box still occupies its natural width); only an unparsable face
    /// with `units_per_em == 0` yields `0`.
    #[must_use]
    #[inline(always)]
    pub fn advance_1000(&self, ch: char) -> u32 {
        let cp = ch as u32;
        if cp < 256 {
            return self.latin1_advances_1000[cp as usize];
        }
        if self.units_per_em == 0 {
            return 0;
        }
        let aw = self.advance_width(self.glyph_index(ch)) as u32;
        aw * 1000 / self.units_per_em as u32
    }

    /// Kerning adjustment between two glyph ids in design units.
    ///
    /// Unsupported or absent kerning tables return zero. This currently supports
    /// legacy TrueType/Microsoft `kern` table version 0, format 0, horizontal
    /// pairs. GPOS pair positioning is tracked separately.
    #[must_use]
    pub fn kerning_between_glyphs(&self, left: u16, right: u16) -> i16 {
        let Some((pairs, n_pairs)) = self.kern0 else {
            return 0;
        };
        let target = ((left as u32) << 16) | right as u32;
        let mut lo = 0usize;
        let mut hi = n_pairs as usize;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(rec) = off_mul(pairs, mid, 6) else {
                return 0;
            };
            let Some(l) = be_u16(&self.data, rec) else {
                return 0;
            };
            let Some(r) = off(rec, 2).and_then(|offset| be_u16(&self.data, offset)) else {
                return 0;
            };
            let key = ((l as u32) << 16) | r as u32;
            if key == target {
                return off(rec, 4)
                    .and_then(|offset| be_i16(&self.data, offset))
                    .unwrap_or(0);
            }
            if key < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        0
    }

    /// Kerning adjustment between two characters in design units.
    #[must_use]
    pub fn kerning(&self, left: char, right: char) -> i16 {
        self.kerning_between_glyphs(self.glyph_index(left), self.glyph_index(right))
    }

    /// Kerning adjustment between two characters in 1/1000 em units.
    #[must_use]
    pub fn kerning_1000(&self, left: char, right: char) -> i32 {
        if self.units_per_em == 0 {
            return 0;
        }
        self.kerning(left, right) as i32 * 1000 / self.units_per_em as i32
    }

    fn cmap4_lookup(&self, cp: u32) -> Option<u16> {
        if cp > 0xFFFF {
            return Some(0);
        }
        let c = cp as u16;
        if let Some(cache) = &self.cmap4_cache {
            return self.cmap4_cached_lookup(c, cache);
        }
        self.cmap4_uncached_lookup(c)
    }

    fn cmap4_cached_lookup(&self, c: u16, cache: &Cmap4Cache) -> Option<u16> {
        let segment = if cache.sorted_by_end {
            let idx = cache.segments.partition_point(|seg| seg.end < c);
            cache.segments.get(idx)
        } else {
            cache.segments.iter().find(|seg| c <= seg.end)
        }?;

        if c < segment.start {
            return Some(0);
        }
        if segment.id_range_offset == 0 {
            return Some(c.wrapping_add(segment.id_delta));
        }
        let gi_addr = off(
            off(
                segment.id_range_offset_pos,
                segment.id_range_offset as usize,
            )?,
            2usize.checked_mul((c - segment.start) as usize)?,
        )?;
        let g = be_u16(&self.data, gi_addr)?;
        Some(if g == 0 {
            0
        } else {
            g.wrapping_add(segment.id_delta)
        })
    }

    fn cmap4_uncached_lookup(&self, c: u16) -> Option<u16> {
        let d = &self.data;
        let base = self.cmap_off;
        let seg_x2 = be_u16(d, off(base, 6)?)? as usize;
        let seg_count = seg_x2 / 2;
        let end_codes = off(base, 14)?;
        let start_codes = off(off(end_codes, seg_x2)?, 2)?; // +2 for reservedPad
        let id_deltas = off(start_codes, seg_x2)?;
        let id_range_offsets = off(id_deltas, seg_x2)?;
        for i in 0..seg_count {
            let end = be_u16(d, off_mul(end_codes, i, 2)?)?;
            if c > end {
                continue;
            }
            let start = be_u16(d, off_mul(start_codes, i, 2)?)?;
            if c < start {
                return Some(0);
            }
            let id_delta = be_u16(d, off_mul(id_deltas, i, 2)?)?;
            let iro_pos = off_mul(id_range_offsets, i, 2)?;
            let id_range_offset = be_u16(d, iro_pos)?;
            if id_range_offset == 0 {
                return Some(c.wrapping_add(id_delta));
            }
            let gi_addr = off(
                off(iro_pos, id_range_offset as usize)?,
                2usize.checked_mul((c - start) as usize)?,
            )?;
            let g = be_u16(d, gi_addr)?;
            return Some(if g == 0 { 0 } else { g.wrapping_add(id_delta) });
        }
        Some(0)
    }

    /// Build a new, minimal, valid TrueType (`glyf`) font containing glyph 0
    /// (`.notdef`) plus exactly the glyphs needed to render `keep` (mapped
    /// through the original `cmap`), transitively closing over composite
    /// components. Returns a fresh sfnt (`0x00010000`) suitable for a PDF
    /// `FontFile2`, or `None` on any failure (missing `glyf`/`loca`/required
    /// table, or a malformed read).
    #[must_use]
    pub fn subset(&self, keep: &[char]) -> Option<Vec<u8>> {
        let seed: Vec<u16> = keep.iter().map(|&c| self.glyph_index(c)).collect();
        // Web-embedding path: include `OS/2` (see `subset_core`) so browser
        // OpenType sanitizers (Chromium's OTS) accept the font instead of
        // silently falling back to system fonts.
        self.subset_core(&seed, keep, true, false)
            .ok()
            .map(|(bytes, _)| bytes)
    }

    /// Subset to an explicit glyph set (the closure still pulls in composite
    /// components), building the `cmap` from `cmap_chars`. Returns the font bytes
    /// plus the old->new glyph id remap — for callers that pre-shaped a glyph
    /// sequence (e.g. GSUB ligatures) and must emit the renumbered ids.
    ///
    /// The map is the ordered projection of [`Font::subset_glyphs_with_lookup`];
    /// prefer that method when a dense lookup table is more useful than an
    /// ordered map (same font bytes, no per-glyph tree nodes).
    ///
    /// # Errors
    /// Returns `None` for a font without `glyf`/`loca` outlines or on a malformed
    /// read (same conditions as [`Font::subset`]).
    pub fn subset_glyphs(
        &self,
        glyphs: &[u16],
        cmap_chars: &[char],
    ) -> Option<(Vec<u8>, std::collections::BTreeMap<u16, u16>)> {
        let (bytes, lookup) = self.subset_glyphs_with_lookup(glyphs, cmap_chars)?;
        let mut new_of = std::collections::BTreeMap::new();
        for (old, new) in lookup.into_iter().enumerate() {
            if new != MISSING_GLYPH_REMAP {
                new_of.insert(u16::try_from(old).ok()?, new);
            }
        }
        Some((bytes, new_of))
    }

    /// Subset to an explicit glyph set (same closure and `cmap` construction as
    /// [`Font::subset_glyphs`]), returning the font bytes plus the subsetter's
    /// own dense old->new lookup: `lookup[old]` is the glyph's renumbered id in
    /// the subset, or [`MISSING_GLYPH_REMAP`] when `old` is not part of it.
    /// The vector has `max(num_glyphs, 1)` entries indexed by old gid — the
    /// exact table the subsetter builds internally, so callers translating
    /// pre-shaped glyph runs need neither an ordered map nor a rebuild of
    /// this very vector. Font bytes are identical to [`Font::subset_glyphs`].
    ///
    /// # Errors
    /// Returns `None` for a font without `glyf`/`loca` outlines or on a malformed
    /// read (same conditions as [`Font::subset`]).
    pub fn subset_glyphs_with_lookup(
        &self,
        glyphs: &[u16],
        cmap_chars: &[char],
    ) -> Option<(Vec<u8>, Vec<u16>)> {
        // PDF font programs do not require `OS/2`; leaving it out keeps the
        // embedded font streams (and existing golden PDF bytes) unchanged.
        self.subset_core(glyphs, cmap_chars, false, false).ok()
    }

    fn subset_core(
        &self,
        seed_glyphs: &[u16],
        cmap_chars: &[char],
        include_os2: bool,
        strict: bool,
    ) -> Result<(Vec<u8>, Vec<u16>), SubsetError> {
        let mut error = SubsetError::new(SubsetErrorKind::Malformed, *b"sfnt", None, None);
        // --- 1. Glyph closure ------------------------------------------------
        // Require TrueType outlines; CFF/`OTTO` fonts cannot be subset here.
        if !self.has_glyf_outlines() {
            return Err(SubsetError::new(
                SubsetErrorKind::UnsupportedFormat,
                *b"sfnt",
                None,
                None,
            ));
        }
        let mut set: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
        set.insert(0);
        for &gid in seed_glyphs {
            if strict && gid >= self.num_glyphs {
                return Err(SubsetError::new(
                    SubsetErrorKind::InvalidGlyph,
                    *b"maxp",
                    Some(gid),
                    None,
                ));
            }
            if gid != 0 && gid < self.num_glyphs {
                set.insert(gid);
            }
        }
        // Transitively pull in composite components until the set is stable.
        // A worklist expands each glyph's components exactly once, so a chain of
        // composites (glyph k referencing k-1 referencing ...) is O(n) instead of
        // the O(n^2) that re-scanning the whole growing set each round would cost.
        // `BTreeSet::insert` returns false for an already-present component, which
        // also terminates cyclic/self-referential composites. The final set — and
        // hence the ascending `old_gids` and the whole subset — is identical.
        let mut worklist: Vec<u16> = set.iter().copied().collect();
        while let Some(gid) = worklist.pop() {
            if strict {
                self.validate_subset_glyph(gid)?;
            }
            if self.is_composite(gid) {
                for c in self.glyph_components(gid) {
                    if c < self.num_glyphs && set.insert(c) {
                        worklist.push(c);
                    }
                }
            }
        }
        let old_gids: Vec<u16> = set.into_iter().collect(); // ascending, 0 first
        // --- 2. Renumber old -> new -----------------------------------------
        // Dense table: new_of_lookup[old] = new gid (or MISSING_GLYPH_REMAP).
        // Returned to callers directly (subset_glyphs_with_lookup); the
        // ordered BTreeMap variant is reconstructed from it on demand.
        let mut new_of_lookup = vec![MISSING_GLYPH_REMAP; usize::from(self.num_glyphs).max(1)];
        for (i, &g) in old_gids.iter().enumerate() {
            let new_gid = u16::try_from(i).ok().ok_or(error)?;
            *new_of_lookup.get_mut(usize::from(g)).ok_or(error)? = new_gid;
        }
        let n = old_gids.len();
        let n_u16 = u16::try_from(n).ok().ok_or(error)?;

        // --- 3. Rebuild glyf + loca (long offsets) --------------------------
        let mut glyf_bytes: Vec<u8> = Vec::with_capacity(n.saturating_mul(64));
        let mut loca_bytes: Vec<u8> =
            Vec::with_capacity(n.checked_add(1).ok_or(error)?.checked_mul(4).ok_or(error)?);
        for &old in &old_gids {
            error = SubsetError::new(SubsetErrorKind::Malformed, *b"glyf", Some(old), None);
            let offset = u32::try_from(glyf_bytes.len()).ok().ok_or(error)?;
            loca_bytes.extend_from_slice(&offset.to_be_bytes());
            let gb = self.subset_glyph_bytes(old, &new_of_lookup).ok_or(error)?;
            glyf_bytes.extend_from_slice(&gb);
            // Pad each glyph to a 4-byte multiple so the next glyph (and every
            // long-loca offset) is word-aligned.
            let rem = glyf_bytes.len() % 4;
            if rem != 0 {
                glyf_bytes.resize(glyf_bytes.len() + (4 - rem), 0);
            }
        }
        let final_offset = u32::try_from(glyf_bytes.len()).ok().ok_or(error)?;
        loca_bytes.extend_from_slice(&final_offset.to_be_bytes());

        // --- 4. Metric/meta tables ------------------------------------------
        // maxp: original bytes with numGlyphs (u16 @ +4) set to n.
        error = SubsetError::new(SubsetErrorKind::Malformed, *b"maxp", None, None);
        let (maxp_off, maxp_len) = find_table_full(&self.data, b"maxp").ok_or(error)?;
        let mut maxp = self
            .data
            .get(maxp_off..off(maxp_off, maxp_len).ok_or(error)?)
            .ok_or(error)?
            .to_vec();
        write_u16(&mut maxp, 4, n_u16).ok_or(error)?;

        // hhea: original bytes with numberOfHMetrics (u16 @ +34) set to n.
        error = SubsetError::new(SubsetErrorKind::Malformed, *b"hhea", None, None);
        let (hhea_off, hhea_len) = find_table_full(&self.data, b"hhea").ok_or(error)?;
        let mut hhea = self
            .data
            .get(hhea_off..off(hhea_off, hhea_len).ok_or(error)?)
            .ok_or(error)?
            .to_vec();
        write_u16(&mut hhea, 34, n_u16).ok_or(error)?;

        // hmtx: n long metrics (advanceWidth + true lsb), no trailing run.
        let mut hmtx: Vec<u8> = Vec::with_capacity(n.checked_mul(4).ok_or(error)?);
        for &old in &old_gids {
            let [a0, a1] = self.advance_width(old).to_be_bytes();
            let [l0, l1] = self.left_side_bearing(old).to_be_bytes();
            hmtx.extend_from_slice(&[a0, a1, l0, l1]);
        }

        // head: original bytes; zero checkSumAdjustment (@ +8), force long loca.
        error = SubsetError::new(SubsetErrorKind::Malformed, *b"head", None, None);
        let (head_off, head_len) = find_table_full(&self.data, b"head").ok_or(error)?;
        let mut head = self
            .data
            .get(head_off..off(head_off, head_len).ok_or(error)?)
            .ok_or(error)?
            .to_vec();
        write_u32(&mut head, 8, 0).ok_or(error)?;
        write_u16(&mut head, 50, 1).ok_or(error)?; // indexToLocFormat = 1 (long)

        // Keep the existing format-4 bytes for small BMP subsets. Large BMP
        // sets first compact their segments; if the u16 table length still
        // cannot fit, Unicode `(0,4)` format 12 has a u32 length instead.
        // Supplementary-plane subsets retain Windows `(3,10)` format 12.
        error = SubsetError::new(SubsetErrorKind::Capacity, *b"cmap", None, None);
        let cmap = if self.subset_reaches_supplementary_plane(cmap_chars, &new_of_lookup) {
            self.build_cmap12(cmap_chars, &new_of_lookup).ok_or(error)?
        } else {
            self.build_cmap4(cmap_chars, &new_of_lookup)
                .or_else(|| self.build_cmap12_with_encoding(cmap_chars, &new_of_lookup, (0, 4)))
                .ok_or(error)?
        };

        // name: minimal valid table (format 0, count 0, stringOffset 6).
        let mut name: Vec<u8> = Vec::with_capacity(6);
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&6u16.to_be_bytes());

        // post: format 3.0, 32 bytes, all metric fields zero.
        let mut post: Vec<u8> = Vec::with_capacity(32);
        post.extend_from_slice(&0x0003_0000u32.to_be_bytes()); // version 3.0
        post.extend_from_slice(&0u32.to_be_bytes()); // italicAngle
        post.extend_from_slice(&0u16.to_be_bytes()); // underlinePosition
        post.extend_from_slice(&0u16.to_be_bytes()); // underlineThickness
        post.extend_from_slice(&0u32.to_be_bytes()); // isFixedPitch
        post.extend_from_slice(&0u32.to_be_bytes()); // minMemType42
        post.extend_from_slice(&0u32.to_be_bytes()); // maxMemType42
        post.extend_from_slice(&0u32.to_be_bytes()); // minMemType1
        post.extend_from_slice(&0u32.to_be_bytes()); // maxMemType1

        // OS/2: copied verbatim from the source face when requested and
        // present. Browsers' OpenType sanitizer (Chromium's OTS) rejects web
        // fonts without an `OS/2` table ("OS/2: missing required table"), so
        // the HTML embedding path opts in. The aggregate fields (average
        // width, Unicode ranges, win metrics) remain those of the full face,
        // which is valid if conservative for a subset. A source face without
        // `OS/2` subsets as before and is rejected by OTS either way.
        let os2: Option<Vec<u8>> = if include_os2 {
            find_table_full(&self.data, b"OS/2")
                .and_then(|(o, l)| Some(self.data.get(o..off(o, l)?)?.to_vec()))
        } else {
            None
        };

        // --- 5. Assemble the sfnt -------------------------------------------
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"head", head),
            (b"hhea", hhea),
            (b"maxp", maxp),
            (b"hmtx", hmtx),
            (b"loca", loca_bytes),
            (b"glyf", glyf_bytes),
            (b"cmap", cmap),
            (b"name", name),
            (b"post", post),
        ];
        if let Some(os2) = os2 {
            tables.push((b"OS/2", os2));
        }
        tables.sort_by(|a, b| a.0.cmp(b.0)); // ascending by tag

        error = SubsetError::new(SubsetErrorKind::Capacity, *b"sfnt", None, None);
        let num_tables = tables.len();
        // searchRange = (2^floor(log2(n)))*16, entrySelector = floor(log2(n)).
        let mut pw: usize = 1;
        let mut es: u16 = 0;
        while pw * 2 <= num_tables {
            pw *= 2;
            es += 1;
        }
        let search_range = (pw as u16).wrapping_mul(16);
        let entry_selector = es;
        let range_shift = (num_tables as u16)
            .wrapping_mul(16)
            .wrapping_sub(search_range);

        let dir_size = 12 + num_tables * 16;
        let mut body: Vec<u8> = Vec::new();
        // (tag, checksum, offset, length)
        let mut records: Vec<([u8; 4], u32, u32, u32)> = Vec::with_capacity(num_tables);
        let mut head_offset: usize = 0;
        for (tag, bytes) in &tables {
            // Align each table's file start to a 4-byte boundary.
            while !(dir_size + body.len()).is_multiple_of(4) {
                body.push(0);
            }
            let table_offset = dir_size + body.len();
            if *tag == b"head" {
                head_offset = table_offset;
            }
            let checksum = table_checksum(bytes);
            records.push((
                **tag,
                checksum,
                u32::try_from(table_offset).ok().ok_or(error)?,
                u32::try_from(bytes.len()).ok().ok_or(error)?,
            ));
            body.extend_from_slice(bytes);
        }
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }

        let mut out: Vec<u8> = Vec::with_capacity(dir_size + body.len());
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfntVersion
        out.extend_from_slice(&(num_tables as u16).to_be_bytes());
        out.extend_from_slice(&search_range.to_be_bytes());
        out.extend_from_slice(&entry_selector.to_be_bytes());
        out.extend_from_slice(&range_shift.to_be_bytes());
        for (tag, checksum, toff, tlen) in &records {
            out.extend_from_slice(tag);
            out.extend_from_slice(&checksum.to_be_bytes());
            out.extend_from_slice(&toff.to_be_bytes());
            out.extend_from_slice(&tlen.to_be_bytes());
        }
        out.extend_from_slice(&body);

        // checkSumAdjustment: 0xB1B0AFBA - checksum(whole file with field zeroed).
        let file_checksum = table_checksum(&out);
        let adj = 0xB1B0_AFBAu32.wrapping_sub(file_checksum);
        write_u32(&mut out, off(head_offset, 8).ok_or(error)?, adj).ok_or(error)?;

        Ok((out, new_of_lookup))
    }

    /// Glyph bytes for the subset: simple glyphs are copied without hinting
    /// instructions; composite glyphs are copied with each component `glyphIndex`
    /// (u16) rewritten from its old gid to its new gid and any trailing
    /// instructions removed. Empty glyphs yield an empty `Vec`.
    fn subset_glyph_bytes(&self, old: u16, new_of: &[u16]) -> Option<Vec<u8>> {
        const ARG_WORDS: u16 = 0x0001;
        const WE_HAVE_SCALE: u16 = 0x0008;
        const MORE: u16 = 0x0020;
        const X_Y_SCALE: u16 = 0x0040;
        const TWO_BY_TWO: u16 = 0x0080;
        const WE_HAVE_INSTRUCTIONS: u16 = 0x0100;

        let data = self.glyph_data(old).unwrap_or(&[]);
        if data.is_empty() {
            return Some(Vec::new());
        }
        let num_contours = be_i16(data, 0)?;
        if num_contours >= 0 {
            return strip_simple_glyph_instructions(data, num_contours as usize);
        }
        // Composite: walk component records, rewriting each glyphIndex.
        let mut out = data.to_vec();
        let mut p = 10usize; // skip numberOfContours + 4x i16 bbox
        let mut instruction_flags_positions = Vec::new();
        let mut dangling_more = false;
        loop {
            let last_flags_pos = p;
            let flags = be_u16(&out, p)?;

            if flags & WE_HAVE_INSTRUCTIONS != 0 {
                instruction_flags_positions.push(p);
            }
            let comp_old = be_u16_at(&out, p, 2)?;
            // A component that fell outside the subset (e.g. a component gid
            // >= numGlyphs in a malformed font — the closure never reaches it)
            // is substituted with `.notdef` (new gid 0, always present) rather
            // than failing the whole font. The composite still renders, minus
            // the one bad component.
            let comp_new = remapped_gid(new_of, comp_old).unwrap_or(0);
            let nb = comp_new.to_be_bytes();
            *out.get_mut(off(p, 2)?)? = nb[0];
            *out.get_mut(off(p, 3)?)? = nb[1];
            p = off(p, 4)?;
            p = off(p, if flags & ARG_WORDS != 0 { 4 } else { 2 })?;
            if flags & WE_HAVE_SCALE != 0 {
                p = off(p, 2)?;
            } else if flags & X_Y_SCALE != 0 {
                p = off(p, 4)?;
            } else if flags & TWO_BY_TWO != 0 {
                p = off(p, 8)?;
            }
            if flags & MORE == 0 {
                break;
            }

            // If MORE_COMPONENTS was set but no bytes remain for a complete
            // component header (flags + gid = 4 bytes), clear the dangling
            // MORE flag on the current record and finish the walk — the same
            // tolerance the component reader applies to a malformed final
            // record, so one bad composite cannot fail the entire subset. A
            // dangling record claiming instructions has no instruction bytes
            // behind it either, so its WE_HAVE_INSTRUCTIONS claim is dropped
            // here and the strip pass below is skipped entirely.
            if off(p, 4).is_none_or(|end| end > out.len()) {
                write_u16(
                    &mut out,
                    last_flags_pos,
                    flags & !(MORE | WE_HAVE_INSTRUCTIONS),
                )?;
                dangling_more = true;
                break;
            }
        }
        if dangling_more {
            for flags_pos in &instruction_flags_positions {
                let flags = be_u16(&out, *flags_pos)?;
                write_u16(&mut out, *flags_pos, flags & !WE_HAVE_INSTRUCTIONS)?;
            }
        } else if !instruction_flags_positions.is_empty() {
            for flags_pos in instruction_flags_positions {
                let flags = be_u16(&out, flags_pos)?;
                write_u16(&mut out, flags_pos, flags & !WE_HAVE_INSTRUCTIONS)?;
            }
            let instruction_len = be_u16(&out, p)? as usize;
            let instruction_start = off(p, 2)?;
            let instruction_end = off(instruction_start, instruction_len)?;
            if instruction_end > out.len() {
                return None;
            }
            out.drain(p..instruction_end);
        }
        Some(out)
    }

    /// Build a complete `cmap` table holding a single format-4 `(3,1)` subtable
    /// mapping every BMP char in `keep` to its NEW gid. Preserve the historical
    /// one-character segments while they fit; only coalesce adjacent equal-delta
    /// mappings when that representation exceeds the format's u16 length.
    fn build_cmap4(&self, keep: &[char], new_of: &[u16]) -> Option<Vec<u8>> {
        // Unique, ascending code -> new gid (0xFFFF reserved for the final seg).
        let mut codes: std::collections::BTreeMap<u16, u16> = std::collections::BTreeMap::new();
        for &ch in keep {
            let cp = ch as u32;
            if cp >= 0xFFFF {
                continue;
            }
            let old = self.glyph_index(ch);
            // Skip a char whose glyph is not in the subset (a malformed source
            // cmap, or a glyph the closure could not reach) instead of failing the
            // whole font; it falls back to `.notdef` at render time.
            let Some(ng) = remapped_gid(new_of, old) else {
                continue;
            };
            codes.insert(cp as u16, ng);
        }
        let legacy_len = 16usize.checked_add(codes.len().checked_add(1)?.checked_mul(8)?)?;
        let compact = u16::try_from(legacy_len).is_err();
        let mut segments: Vec<(u16, u16, u16)> = Vec::with_capacity(codes.len());
        for (code, gid) in codes {
            let delta = gid.wrapping_sub(code);
            if let Some((_, end, _)) = segments.last_mut().filter(|(_, end, previous_delta)| {
                compact && end.checked_add(1) == Some(code) && *previous_delta == delta
            }) {
                *end = code;
            } else {
                segments.push((code, code, delta));
            }
        }
        let seg_count = segments.len().checked_add(1)?; // + final 0xFFFF segment
        let sub_len = 16usize.checked_add(seg_count.checked_mul(8)?)?;
        let sub_len_u16 = u16::try_from(sub_len).ok()?;
        let seg_count_x2 = u16::try_from(seg_count.checked_mul(2)?).ok()?;

        let mut pw: usize = 1;
        let mut es: u16 = 0;
        while pw * 2 <= seg_count {
            pw *= 2;
            es += 1;
        }
        let search_range = u16::try_from(pw.checked_mul(2)?).ok()?;
        let entry_selector = es;
        let range_shift = seg_count_x2.checked_sub(search_range)?;

        let mut sub: Vec<u8> = Vec::with_capacity(sub_len);
        sub.extend_from_slice(&4u16.to_be_bytes()); // format
        sub.extend_from_slice(&sub_len_u16.to_be_bytes()); // length
        sub.extend_from_slice(&0u16.to_be_bytes()); // language
        sub.extend_from_slice(&seg_count_x2.to_be_bytes()); // segCountX2
        sub.extend_from_slice(&search_range.to_be_bytes());
        sub.extend_from_slice(&entry_selector.to_be_bytes());
        sub.extend_from_slice(&range_shift.to_be_bytes());
        // endCode[]
        for &(_, end, _) in &segments {
            sub.extend_from_slice(&end.to_be_bytes());
        }
        sub.extend_from_slice(&0xFFFFu16.to_be_bytes());
        // reservedPad
        sub.extend_from_slice(&0u16.to_be_bytes());
        // startCode[]
        for &(start, _, _) in &segments {
            sub.extend_from_slice(&start.to_be_bytes());
        }
        sub.extend_from_slice(&0xFFFFu16.to_be_bytes());
        // idDelta[]: (code + idDelta) & 0xFFFF == new gid.
        for &(_, _, delta) in &segments {
            sub.extend_from_slice(&delta.to_be_bytes());
        }
        // Final segment idDelta = 1.
        sub.extend_from_slice(&1u16.to_be_bytes());
        // idRangeOffset[] (all zero, glyphIdArray empty).
        for _ in &segments {
            sub.extend_from_slice(&0u16.to_be_bytes());
        }
        sub.extend_from_slice(&0u16.to_be_bytes());

        let mut cmap: Vec<u8> = Vec::with_capacity(12 + sub.len());
        cmap.extend_from_slice(&0u16.to_be_bytes()); // version
        cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
        cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID (Windows)
        cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID (Unicode BMP)
        cmap.extend_from_slice(&12u32.to_be_bytes()); // subtable offset
        cmap.extend_from_slice(&sub);
        Some(cmap)
    }

    /// Whether any char in `keep` maps to a supplementary-plane codepoint
    /// with a surviving glyph, which format 4's u16 segments cannot address.
    fn subset_reaches_supplementary_plane(&self, keep: &[char], new_of: &[u16]) -> bool {
        keep.iter().any(|&ch| {
            (ch as u32) >= 0x1_0000 && remapped_gid(new_of, self.glyph_index(ch)).is_some()
        })
    }

    /// Build a complete `cmap` table holding a single format-12 subtable under
    /// the supplied Unicode encoding record, mapping every kept char — math
    /// alphanumeric letters included — to its NEW gid. Entries merge into a
    /// group only where both the codepoints and their new gids are fully
    /// contiguous; otherwise one single-char group per entry, mirroring
    /// `build_cmap4`'s segment shape. Output stays deterministic.
    fn build_cmap12(&self, keep: &[char], new_of: &[u16]) -> Option<Vec<u8>> {
        self.build_cmap12_with_encoding(keep, new_of, (3, 10))
    }

    fn build_cmap12_with_encoding(
        &self,
        keep: &[char],
        new_of: &[u16],
        encoding_record: (u16, u16),
    ) -> Option<Vec<u8>> {
        // Unique, ascending codepoint -> new gid.
        let mut codes: std::collections::BTreeMap<u32, u16> = std::collections::BTreeMap::new();
        for &ch in keep {
            let old = self.glyph_index(ch);
            let Some(ng) = remapped_gid(new_of, old) else {
                continue;
            };
            codes.insert(u32::from(ch), ng);
        }
        struct Group {
            start_cp: u32,
            end_cp: u32,
            start_gid: u16,
        }
        let mut groups: Vec<Group> = Vec::with_capacity(codes.len());
        for (&cp, &ng) in &codes {
            match groups.last_mut() {
                Some(g)
                    if g.end_cp.checked_add(1) == Some(cp)
                        && u64::from(g.start_gid) + (g.end_cp - g.start_cp) as u64 + 1
                            == u64::from(ng) =>
                {
                    g.end_cp = cp;
                }
                _ => groups.push(Group {
                    start_cp: cp,
                    end_cp: cp,
                    start_gid: ng,
                }),
            }
        }

        let sub_len = 16usize.checked_add(groups.len().checked_mul(12)?)?;
        if sub_len > u32::MAX as usize {
            return None;
        }
        let mut sub: Vec<u8> = Vec::with_capacity(sub_len);
        sub.extend_from_slice(&12u16.to_be_bytes()); // format
        sub.extend_from_slice(&0u16.to_be_bytes()); // reserved
        sub.extend_from_slice(&(sub_len as u32).to_be_bytes()); // length
        sub.extend_from_slice(&0u32.to_be_bytes()); // language
        sub.extend_from_slice(&(groups.len() as u32).to_be_bytes()); // numGroups
        for g in &groups {
            sub.extend_from_slice(&g.start_cp.to_be_bytes());
            sub.extend_from_slice(&g.end_cp.to_be_bytes());
            sub.extend_from_slice(&u32::from(g.start_gid).to_be_bytes());
        }

        let mut cmap: Vec<u8> = Vec::with_capacity(12 + sub.len());
        cmap.extend_from_slice(&0u16.to_be_bytes()); // version
        cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
        cmap.extend_from_slice(&encoding_record.0.to_be_bytes()); // platformID
        cmap.extend_from_slice(&encoding_record.1.to_be_bytes()); // encodingID
        cmap.extend_from_slice(&12u32.to_be_bytes()); // subtable offset
        cmap.extend_from_slice(&sub);
        Some(cmap)
    }

    fn cmap12_lookup(&self, cp: u32) -> Option<u16> {
        self.cmap12_index.as_ref()?.lookup(&self.data, cp)
    }
}

fn remapped_gid(new_of: &[u16], old: u16) -> Option<u16> {
    match new_of.get(usize::from(old)).copied()? {
        MISSING_GLYPH_REMAP => None,
        gid => Some(gid),
    }
}

fn strip_simple_glyph_instructions(data: &[u8], contour_count: usize) -> Option<Vec<u8>> {
    let instruction_len_offset = off(10, contour_count.checked_mul(2)?)?;
    let instruction_len = be_u16(data, instruction_len_offset)? as usize;
    let instruction_start = off(instruction_len_offset, 2)?;
    let instruction_end = off(instruction_start, instruction_len)?;
    if instruction_end > data.len() {
        return None;
    }

    let mut out = Vec::with_capacity(data.len().saturating_sub(instruction_len));
    out.extend_from_slice(data.get(..instruction_len_offset)?);
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(data.get(instruction_end..)?);
    Some(out)
}

fn parse_cmap4_cache(d: &[u8], base: usize) -> Option<Cmap4Cache> {
    let seg_x2 = be_u16(d, off(base, 6)?)? as usize;
    let seg_count = seg_x2 / 2;
    let end_codes = off(base, 14)?;
    let start_codes = off(off(end_codes, seg_x2)?, 2)?;
    let id_deltas = off(start_codes, seg_x2)?;
    let id_range_offsets = off(id_deltas, seg_x2)?;

    let mut segments = Vec::with_capacity(seg_count);
    let mut sorted_by_end = true;
    let mut prev_end: Option<u16> = None;
    for i in 0..seg_count {
        let end = be_u16(d, off_mul(end_codes, i, 2)?)?;
        let start = be_u16(d, off_mul(start_codes, i, 2)?)?;
        let id_delta = be_u16(d, off_mul(id_deltas, i, 2)?)?;
        let id_range_offset_pos = off_mul(id_range_offsets, i, 2)?;
        let id_range_offset = be_u16(d, id_range_offset_pos)?;
        if prev_end.is_some_and(|prev| end < prev) {
            sorted_by_end = false;
        }
        prev_end = Some(end);
        segments.push(Cmap4Segment {
            start,
            end,
            id_delta,
            id_range_offset,
            id_range_offset_pos,
        });
    }

    Some(Cmap4Cache {
        segments,
        sorted_by_end,
    })
}

/// Choose the best Unicode `cmap` subtable, returning its absolute offset and
/// format. Prefers a full-repertoire format-12 `(3,10)`/`(0,*)` table, then a
/// BMP format-4 `(3,1)`/`(0,*)` table.
fn select_cmap(d: &[u8], cmap: usize) -> Option<(usize, u16)> {
    let num = be_u16(d, off(cmap, 2)?)? as usize;
    let mut best: Option<(usize, u16, u8)> = None; // (offset, format, rank)
    for i in 0..num {
        let rec = off_mul(off(cmap, 4)?, i, 8)?;
        let platform = be_u16(d, rec)?;
        let encoding = be_u16(d, off(rec, 2)?)?;
        let sub = off(cmap, be_u32(d, off(rec, 4)?)? as usize)?;
        let format = be_u16(d, sub)?;
        let unicode = matches!((platform, encoding), (0, _) | (3, 1) | (3, 10));
        if !unicode {
            continue;
        }
        let rank = match format {
            12 => 3,
            4 => {
                if (platform, encoding) == (3, 1) || platform == 0 {
                    2
                } else {
                    1
                }
            }
            _ => continue,
        };
        if best.is_none_or(|(_, _, r)| rank > r) {
            best = Some((sub, format, rank));
        }
    }
    best.map(|(off, fmt, _)| (off, fmt))
}

// ===========================================================================
// OpenType GPOS pair-kerning parser (clean-room). Corrected version.
//
// Reuses existing module helpers be_u16/be_i16/be_u32/find_table_full.
// No unsafe, no unwrap/expect/panic; every read AND every allocation is
// bounds-checked against the font data.
// ===========================================================================

/// Hasher for packed `(left << 16) | right` kern-pair keys: a single
/// multiply-rotate mix, far cheaper than the default SipHash for the
/// O(pairs) `pair()` lookups in layout and TJ generation. Deterministic.
#[derive(Default)]
struct PairKeyHasher(u64);

impl std::hash::Hasher for PairKeyHasher {
    fn write_u32(&mut self, v: u32) {
        self.0 = u64::from(v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write(&mut self, _bytes: &[u8]) {
        // Keys are always written via `write_u32`.
    }

    fn finish(&self) -> u64 {
        let mut x = self.0;
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 32;
        x
    }
}

type PairMap = std::collections::HashMap<u32, i16, std::hash::BuildHasherDefault<PairKeyHasher>>;

/// Pack a kern pair into the u32 key `PairMap` is keyed on.
fn pair_key(left: u16, right: u16) -> u32 {
    (u32::from(left) << 16) | u32::from(right)
}

/// A class-definition table (`ClassDef`), used by Pair Adjustment format 2.
#[derive(Clone, Debug)]
enum ClassDef {
    /// `startGlyphID` + dense `classValueArray`.
    Format1 { start: u16, classes: Vec<u16> },
    /// `(startGlyphID, endGlyphID, class)` ranges. `dense` marks ranges that
    /// are sorted by start and pairwise non-overlapping (the spec-mandated
    /// shape), which lets `class()` binary-search instead of linearly scanning.
    Format2 {
        ranges: Vec<(u16, u16, u16)>,
        dense: bool,
    },
}

impl ClassDef {
    /// Upper bound for the 128 class lookups used by the ASCII projection.
    fn ascii_work(&self) -> usize {
        let per_glyph = match self {
            Self::Format1 { .. } => 1,
            Self::Format2 {
                ranges,
                dense: true,
            } => (usize::BITS - ranges.len().leading_zeros()) as usize + 1,
            Self::Format2 {
                ranges,
                dense: false,
            } => ranges.len().max(1),
        };
        128usize.saturating_mul(per_glyph)
    }

    /// Class of `g`; glyphs not covered by any entry are class 0.
    fn class(&self, g: u16) -> u16 {
        match self {
            ClassDef::Format1 { start, classes } => {
                if g >= *start {
                    let i = (g - *start) as usize;
                    if i < classes.len() {
                        return classes[i];
                    }
                }
                0
            }
            ClassDef::Format2 { ranges, dense } => {
                if *dense {
                    // Last range whose start is <= g; the range covers g iff
                    // its end reaches g (ranges are sorted + non-overlapping).
                    let idx = ranges.partition_point(|&(s, _, _)| s <= g);
                    if idx > 0 {
                        let (_, e, c) = ranges[idx - 1];
                        if g <= e {
                            return c;
                        }
                    }
                    0
                } else {
                    for &(s, e, c) in ranges {
                        if g >= s && g <= e {
                            return c;
                        }
                    }
                    0
                }
            }
        }
    }
}

/// One parsed Pair Adjustment subtable (`lookupType` 2), reduced to the
/// `xAdvance` of `valueRecord1` (the only field we apply).
#[derive(Clone, Debug)]
enum KernSubtable {
    /// Specific-pair kerning: packed `(left << 16) | right` -> `xAdvance`.
    Format1 { pairs: PairMap },
    /// Class-based kerning.
    Format2 {
        /// First-glyph coverage, sorted ascending for `binary_search`.
        coverage: Vec<u16>,
        class1: ClassDef,
        class2: ClassDef,
        /// Declared matrix dimensions; needed to reject out-of-range class
        /// values that would otherwise index a wrong matrix cell.
        class1_count: u16,
        class2_count: u16,
        /// Row-major `xAdvance` matrix: `matrix[c1 * class2_count + c2]`.
        /// Empty iff both value formats are empty (all adjustments are 0).
        matrix: Vec<i16>,
    },
}

impl KernSubtable {
    /// Charge the expanded lookup graph, not merely unique parsed bytes. One
    /// subtable can emit at most 128² ASCII cells even with duplicate cmap
    /// mappings. Reusing a large subtable in many lookup/feature alternatives
    /// must not multiply scalar or ASCII initialization work without a bound.
    fn ascii_work(&self) -> usize {
        match self {
            Self::Format1 { pairs } if pairs.is_empty() => 1,
            Self::Format1 { pairs } => pairs.len().saturating_add(128 * 128),
            Self::Format2 { coverage, .. } if coverage.is_empty() => 1,
            Self::Format2 {
                coverage,
                class1,
                class2,
                ..
            } => {
                let coverage_work = (usize::BITS - coverage.len().leading_zeros()) as usize + 1;
                (128 * 128usize)
                    .saturating_add(128 * coverage_work)
                    .saturating_add(class1.ascii_work())
                    .saturating_add(class2.ascii_work())
            }
        }
    }

    /// Returns `Some(xAdvance)` if this subtable defines `(left, right)`.
    ///
    /// For format 2 a `Some(0)` is returned when `left` is covered but the
    /// resolved record is zero or the classes fall outside the declared
    /// dimensions — that still counts as a defined (first) match.
    fn lookup(&self, left: u16, right: u16) -> Option<i16> {
        match self {
            KernSubtable::Format1 { pairs } => pairs.get(&pair_key(left, right)).copied(),
            KernSubtable::Format2 {
                coverage,
                class1,
                class2,
                class1_count,
                class2_count,
                matrix,
            } => {
                // Format 2 only applies when `left` is in coverage.
                if coverage.binary_search(&left).is_err() {
                    return None;
                }
                let c1 = class1.class(left) as usize;
                let c2 = class2.class(right) as usize;
                let c1_count = *class1_count as usize;
                let c2_count = *class2_count as usize;
                // Out-of-range class values must NOT wrap into another row.
                if c1 >= c1_count || c2 >= c2_count {
                    return Some(0);
                }
                // Zero-length value records => every adjustment is 0.
                if matrix.is_empty() {
                    return Some(0);
                }
                let idx = c1.checked_mul(c2_count)?.checked_add(c2)?;
                // idx is guaranteed < matrix.len() given the bounds above, but
                // fall back to 0 defensively rather than ever returning None.
                Some(matrix.get(idx).copied().unwrap_or(0))
            }
        }
    }
}

/// Parsed GPOS `kern`-feature pair positioning for a font.
///
/// Built once via [`Font::gpos_kerning`]; [`Kerning::pair`] is a cheap,
/// allocation-free lookup. An empty `Kerning` (no GPOS / no kern feature /
/// malformed) makes every `pair()` return 0.
#[derive(Clone, Debug, Default)]
pub struct Kerning {
    subtables: Vec<KernSubtable>,
    /// First matching subtable wins within each lookup. Shared subtable bytes
    /// are retained once even when distinct lookups refer to the same data.
    lookups: Vec<Vec<usize>>,
    /// Separate `kern` feature records are alternatives (often script-specific).
    /// Each entry selects a lookup and its number of distinct LookupList indices.
    /// Collapsing aliases retains additive semantics without repeated traversal.
    features: Vec<Vec<(usize, u32)>>,
}

impl Kerning {
    /// x-advance adjustment (font design units) applied between `left` and
    /// `right` glyph ids; 0 if no kern pair applies.
    ///
    /// The first `kern` feature defining this pair is used. Its separate
    /// lookups accumulate; only the first matching subtable within a lookup
    /// wins, including a defined zero. This focused API does not select a
    /// script/language; use [`Font::shape`] for explicit shaping context.
    /// Results outside the public `i16` range are clamped after accumulation.
    #[must_use]
    pub fn pair(&self, left: u16, right: u16) -> i16 {
        for feature in &self.features {
            let mut matched = false;
            let mut value = 0i64;
            for &(lookup, count) in feature {
                for &subtable in &self.lookups[lookup] {
                    if let Some(adjustment) = self.subtables[subtable].lookup(left, right) {
                        matched = true;
                        value += i64::from(adjustment) * i64::from(count);
                        break;
                    }
                }
            }
            if matched {
                return clamp_kerning(value);
            }
        }
        0
    }

    /// Enumerates the ASCII byte pairs this kerning adjusts, replacing the
    /// 16,384-pair brute force over [`Kerning::pair`].
    ///
    /// For every byte pair `(l, r)` with `pair(glyph_of(l), glyph_of(r)) != 0`
    /// — where `glyph_of` maps the 128 ASCII bytes to glyph ids, possibly
    /// several bytes to one glyph — calls `emit(l, r, v)` with `v` exactly
    /// equal to that `pair` result (separate lookups accumulate, defined zeros
    /// shadow only later subtables in the same lookup). Pairs resolving to 0
    /// are never emitted: a zero-initialized matrix already holds their value,
    /// so `emit` fires once per nonzero cell. The order of `emit` calls across
    /// distinct pairs is unspecified (format-1 pair maps hash-scatter), so
    /// `emit` must be order-independent.
    ///
    /// Cost is proportional to what the tables actually contain — format-1
    /// pair-map entries and format-2 coverage glyphs — instead of the full
    /// 128x128 cross product.
    pub fn for_each_ascii_pair(
        &self,
        glyph_of: impl Fn(u8) -> u16,
        mut emit: impl FnMut(u8, u8, i16),
    ) {
        if self.features.is_empty() {
            return;
        }
        let glyphs: [u16; 128] = std::array::from_fn(|b| glyph_of(b as u8));
        // Byte index sorted by glyph id so a subtable pair locates its bytes
        // with two binary searches; duplicate gids stay as duplicate entries.
        let mut by_glyph: Vec<(u16, u8)> = glyphs
            .iter()
            .enumerate()
            .map(|(b, &g)| (g, b as u8))
            .collect();
        by_glyph.sort_unstable();

        // Scratch lives on the heap, including on the small WASM stack. Sparse
        // touched cells avoid clearing/scanning an ASCII matrix per feature.
        let mut resolved = vec![false; 128 * 128];
        let mut unresolved_rows = [128u16; 128];
        let mut lookup_seen = vec![0usize; 128 * 128];
        let mut feature_seen = vec![false; 128 * 128];
        let mut values = vec![0i64; 128 * 128];
        let mut touched = Vec::new();
        let mut epoch = 0usize;

        for feature in &self.features {
            for &(lookup, count) in feature {
                epoch += 1;
                for &subtable in &self.lookups[lookup] {
                    self.subtables[subtable].for_each_ascii_match(
                        &glyphs,
                        &by_glyph,
                        &unresolved_rows,
                        |l, r, adjustment| {
                            let index = usize::from(l) * 128 + usize::from(r);
                            if resolved[index] || lookup_seen[index] == epoch {
                                return;
                            }
                            lookup_seen[index] = epoch;
                            if !feature_seen[index] {
                                feature_seen[index] = true;
                                touched.push(index);
                            }
                            values[index] += i64::from(adjustment) * i64::from(count);
                        },
                    );
                }
            }
            for index in touched.drain(..) {
                resolved[index] = true;
                let l = index / 128;
                unresolved_rows[l] -= 1;
                let value = clamp_kerning(values[index]);
                if value != 0 {
                    emit(l as u8, (index % 128) as u8, value);
                }
            }
        }
    }

    #[cfg(test)]
    fn from_subtables(subtables: Vec<KernSubtable>) -> Self {
        Self {
            lookups: vec![(0..subtables.len()).collect()],
            features: vec![vec![(0, 1)]],
            subtables,
        }
    }
}

fn clamp_kerning(value: i64) -> i16 {
    value.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

impl KernSubtable {
    /// Enumerate defined cells, including zero. Lookup and feature precedence
    /// are applied by the caller; duplicate cmap glyphs retain distinct bytes.
    fn for_each_ascii_match(
        &self,
        glyphs: &[u16; 128],
        by_glyph: &[(u16, u8)],
        unresolved_rows: &[u16; 128],
        mut emit: impl FnMut(u8, u8, i16),
    ) {
        match self {
            Self::Format1 { pairs } => {
                for (&key, &value) in pairs {
                    let left = (key >> 16) as u16;
                    let right = (key & 0xFFFF) as u16;
                    let ls = by_glyph.partition_point(|&(g, _)| g < left);
                    let le = by_glyph.partition_point(|&(g, _)| g <= left);
                    let rs = by_glyph.partition_point(|&(g, _)| g < right);
                    let re = by_glyph.partition_point(|&(g, _)| g <= right);
                    for &(_, l) in &by_glyph[ls..le] {
                        if unresolved_rows[usize::from(l)] == 0 {
                            continue;
                        }
                        for &(_, r) in &by_glyph[rs..re] {
                            emit(l, r, value);
                        }
                    }
                }
            }
            Self::Format2 {
                coverage,
                class1,
                class2,
                class1_count,
                class2_count,
                matrix,
            } => {
                if coverage.is_empty() {
                    return;
                }
                let c2_of: [u16; 128] = std::array::from_fn(|b| class2.class(glyphs[b]));
                let c1_count = usize::from(*class1_count);
                let c2_count = usize::from(*class2_count);
                for l in 0..128u8 {
                    if unresolved_rows[usize::from(l)] == 0
                        || coverage.binary_search(&glyphs[usize::from(l)]).is_err()
                    {
                        continue;
                    }
                    let c1 = usize::from(class1.class(glyphs[usize::from(l)]));
                    for r in 0..128u8 {
                        let value = if c1 >= c1_count
                            || usize::from(c2_of[usize::from(r)]) >= c2_count
                            || matrix.is_empty()
                        {
                            Some(0)
                        } else {
                            c1.checked_mul(c2_count)
                                .and_then(|m| m.checked_add(usize::from(c2_of[usize::from(r)])))
                                .map(|idx| matrix.get(idx).copied().unwrap_or(0))
                        };
                        if let Some(value) = value {
                            emit(l, r, value);
                        }
                    }
                }
            }
        }
    }
}

/// ValueRecord byte size = popcount(valueFormat) * 2.
fn value_record_size(value_format: u16) -> usize {
    value_format.count_ones() as usize * 2
}

/// Reads the `xAdvance` (0x0004) i16 of a ValueRecord starting at `off`.
///
/// Returns `Some(0)` when X_ADVANCE is not present, `None` only when the bytes
/// are missing. The field offset within the record is `2 * popcount(vf & 0x0003)`
/// (skip X/Y placement if set).
fn value_record_x_advance(d: &[u8], off: usize, value_format: u16) -> Option<i16> {
    const X_ADVANCE: u16 = 0x0004;
    if value_format & X_ADVANCE == 0 {
        return Some(0);
    }
    let skip = (value_format & 0x0003).count_ones() as usize * 2;
    be_i16(d, off.checked_add(skip)?)
}

/// Parses a Coverage table at `cov`, returning glyph ids ordered by coverage
/// index (index `i` -> returned vec position `i`).
#[cfg(test)]
fn parse_coverage_glyphs(d: &[u8], cov: usize) -> Option<Vec<u16>> {
    parse_coverage_glyphs_budgeted(d, cov, &mut LayoutBudget::new())
}

fn parse_coverage_glyphs_budgeted(
    d: &[u8],
    cov: usize,
    budget: &mut LayoutBudget,
) -> Option<Vec<u16>> {
    budget.spend(1)?;
    let format = be_u16(d, cov)?;
    match format {
        1 => {
            let count = usize::from(be_u16_at(d, cov, 2)?);
            let start = off(cov, 4)?;
            let bytes = d.get(start..off_mul(start, count, 2)?)?;
            budget.spend(count)?;
            Some(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_be_bytes(pair))
                    .collect(),
            )
        }
        2 => {
            let range_count = usize::from(be_u16_at(d, cov, 2)?);
            budget.spend(range_count)?;
            // Coverage indices, rather than source range order, determine
            // the result. Charge every claimed span before expansion, even
            // if ranges overlap or reuse the same coverage indices.
            let mut by_index: std::collections::BTreeMap<u32, u16> =
                std::collections::BTreeMap::new();
            let mut total = 0usize;
            for i in 0..range_count {
                let rec = off_mul(off(cov, 4)?, i, 6)?;
                let start = u32::from(be_u16(d, rec)?);
                let end = u32::from(be_u16_at(d, rec, 2)?);
                let start_idx = u32::from(be_u16_at(d, rec, 4)?);
                if end < start {
                    continue;
                }
                let span = (end - start + 1) as usize;
                total = total.checked_add(span)?;
                if total > MAX_COVERAGE_GLYPHS {
                    return None;
                }
                budget.spend(span)?;
                let mut g = start;
                let mut idx = start_idx;
                while g <= end {
                    by_index.insert(idx, g as u16);
                    g += 1;
                    idx += 1;
                }
            }
            Some(by_index.into_values().collect())
        }
        _ => None,
    }
}

/// Parses a ClassDef table at `cd`.
#[cfg(test)]
fn parse_class_def(d: &[u8], cd: usize) -> Option<ClassDef> {
    parse_class_def_budgeted(d, cd, &mut LayoutBudget::new())
}

fn parse_class_def_budgeted(d: &[u8], cd: usize, budget: &mut LayoutBudget) -> Option<ClassDef> {
    let format = be_u16(d, cd)?;
    match format {
        1 => {
            let start = be_u16_at(d, cd, 2)?;
            let count = be_u16_at(d, cd, 4)? as usize;
            let base = off(cd, 6)?;
            bytes_at(d, base, count.checked_mul(2)?)?;
            budget.spend(count)?;
            let mut classes = Vec::with_capacity(count);
            for i in 0..count {
                classes.push(be_u16(d, off_mul(base, i, 2)?)?);
            }
            Some(ClassDef::Format1 { start, classes })
        }
        2 => {
            let range_count = be_u16_at(d, cd, 2)? as usize;
            let base = off(cd, 4)?;
            bytes_at(d, base, range_count.checked_mul(6)?)?;
            budget.spend(range_count)?;
            let mut ranges = Vec::with_capacity(range_count);
            for i in 0..range_count {
                let rec = off_mul(base, i, 6)?;
                let s = be_u16(d, rec)?;
                let e = be_u16_at(d, rec, 2)?;
                let c = be_u16_at(d, rec, 4)?;
                ranges.push((s, e, c));
            }
            // Preserve the existing first-match behavior for overlapping
            // ranges; well-formed disjoint ranges retain binary lookup.
            ranges.sort_by_key(|&(s, _, _)| s);
            let dense = ranges
                .windows(2)
                .all(|w| w[0].1 < w[1].0 || (w[0].1 == w[1].0 && w[0].2 == w[1].2));
            Some(ClassDef::Format2 { ranges, dense })
        }
        _ => None,
    }
}

/// Parses a Pair Adjustment subtable (`lookupType` 2) whose start is `sub`.
#[cfg(test)]
fn parse_pair_subtable(d: &[u8], sub: usize) -> Option<KernSubtable> {
    parse_pair_subtable_budgeted(d, sub, &mut LayoutBudget::new())
}

fn parse_pair_subtable_budgeted(
    d: &[u8],
    sub: usize,
    budget: &mut LayoutBudget,
) -> Option<KernSubtable> {
    let pos_format = be_u16(d, sub)?;
    match pos_format {
        1 => parse_pair_format1(d, sub, budget),
        2 => parse_pair_format2(d, sub, budget),
        _ => None,
    }
}

/// Pair Adjustment format 1 (specific pairs).
fn parse_pair_format1(d: &[u8], sub: usize, budget: &mut LayoutBudget) -> Option<KernSubtable> {
    let cov_off = be_u16_at(d, sub, 2)? as usize;
    let vf1 = be_u16_at(d, sub, 4)?;
    let vf2 = be_u16_at(d, sub, 6)?;
    let pair_set_count = be_u16_at(d, sub, 8)? as usize;

    let rec1_size = value_record_size(vf1);
    let rec2_size = value_record_size(vf2);
    // Each PairValueRecord: secondGlyph(2) + valueRecord1 + valueRecord2.
    let pair_rec_size = off(2, off(rec1_size, rec2_size)?)?;

    let coverage = parse_coverage_glyphs_budgeted(d, off(sub, cov_off)?, budget)?;

    let mut pairs: PairMap = std::collections::HashMap::default();

    // Bound total work: PairSet offsets may all alias one target, so a font of
    // O(pair_set_count + pair_value_count) bytes can otherwise drive their product
    // in iterations — a CPU-hang DoS on an untrusted host font.
    let mut work: usize = 0;
    for i in 0..pair_set_count {
        budget.spend(1)?;
        work += 1;
        if work > MAX_LAYOUT_GLYPHS {
            break;
        }
        // PairSet for coverage-index i is for coverage glyph at position i.
        let Some(left_glyph) = coverage.get(i).copied() else {
            continue;
        };
        let Some(ps_off) = off_mul(off(sub, 10)?, i, 2).and_then(|slot| be_u16(d, slot)) else {
            continue;
        };
        let Some(ps) = off(sub, ps_off as usize) else {
            continue;
        };
        let Some(pair_value_count) = be_u16(d, ps) else {
            continue;
        };
        let Some(mut p) = off(ps, 2) else {
            continue;
        };
        for _ in 0..pair_value_count {
            budget.spend(1)?;
            work += 1;
            if work > MAX_LAYOUT_GLYPHS {
                break;
            }
            let Some(second) = be_u16(d, p) else {
                break;
            };
            let x_adv = off(p, 2)
                .and_then(|value_off| value_record_x_advance(d, value_off, vf1))
                .unwrap_or(0);
            // First subtable / first record wins for a given pair.
            pairs.entry(pair_key(left_glyph, second)).or_insert(x_adv);
            let Some(np) = p.checked_add(pair_rec_size) else {
                break;
            };
            p = np;
        }
    }

    Some(KernSubtable::Format1 { pairs })
}

/// Pair Adjustment format 2 (class-based).
fn parse_pair_format2(d: &[u8], sub: usize, budget: &mut LayoutBudget) -> Option<KernSubtable> {
    let cov_off = be_u16_at(d, sub, 2)? as usize;
    let vf1 = be_u16_at(d, sub, 4)?;
    let vf2 = be_u16_at(d, sub, 6)?;
    let class_def1_off = be_u16_at(d, sub, 8)? as usize;
    let class_def2_off = be_u16_at(d, sub, 10)? as usize;
    let class1_count = be_u16_at(d, sub, 12)? as usize;
    let class2_count = be_u16_at(d, sub, 14)? as usize;

    let rec1_size = value_record_size(vf1);
    let rec2_size = value_record_size(vf2);
    let class_rec_size = off(rec1_size, rec2_size)?;

    // Class1Record[]: each holds class2_count Class2Records (record[c1][c2]).
    let matrix_base = off(sub, 16)?;
    let cell_count = class1_count.checked_mul(class2_count)?;

    // Never allocate/iterate based on untrusted class counts unless the
    // declared matrix actually fits within the font data.
    let matrix: Vec<i16> = if class_rec_size == 0 {
        // Both value formats empty => every xAdvance is 0; store nothing.
        Vec::new()
    } else {
        let needed = cell_count.checked_mul(class_rec_size)?;
        let end = matrix_base.checked_add(needed)?;
        if end > d.len() {
            // Matrix cannot fit -> malformed; drop this subtable.
            return None;
        }
        budget.spend(cell_count)?;
        let mut m = Vec::with_capacity(cell_count);
        for idx in 0..cell_count {
            let cell = off_mul(matrix_base, idx, class_rec_size)?;
            // In-bounds by the check above; reads only xAdvance of record1.
            let x_adv = value_record_x_advance(d, cell, vf1).unwrap_or(0);
            m.push(x_adv);
        }
        m
    };

    let mut coverage = parse_coverage_glyphs_budgeted(d, off(sub, cov_off)?, budget)?;
    coverage.sort_unstable();

    let class1 = parse_class_def_budgeted(d, off(sub, class_def1_off)?, budget)?;
    let class2 = parse_class_def_budgeted(d, off(sub, class_def2_off)?, budget)?;

    Some(KernSubtable::Format2 {
        coverage,
        class1,
        class2,
        class1_count: class1_count as u16,
        class2_count: class2_count as u16,
        matrix,
    })
}

/// Resolves an Extension Positioning subtable (`lookupType` 9), returning
/// `(extensionLookupType, realSubtableOffset)`.
fn resolve_extension(d: &[u8], sub: usize) -> Option<(u16, usize)> {
    let pos_format = be_u16(d, sub)?;
    if pos_format != 1 {
        return None;
    }
    let ext_type = be_u16_at(d, sub, 2)?;
    let ext_off = be_u32_at(d, sub, 4)? as usize;
    Some((ext_type, sub.checked_add(ext_off)?))
}

impl Font {
    /// Parses the GPOS `kern` feature once into a [`Kerning`] structure.
    ///
    /// Returns an empty `Kerning` (every `pair()` -> 0) when the font has no
    /// GPOS table, no `kern` feature, or the relevant offsets are malformed.
    /// Excessive aggregate layout work also returns the empty fallback.
    #[must_use]
    pub fn gpos_kerning(&self) -> Kerning {
        self.parse_gpos_kerning().unwrap_or_default()
    }

    fn parse_gpos_kerning(&self) -> Option<Kerning> {
        let (start, len) = find_table_full(&self.data, b"GPOS")?;
        let d = bytes_at(&self.data, start, len)?;
        parse_gpos_table(d, &mut LayoutBudget::new())
    }
}

/// Read only the declared GPOS bytes. One budget covers all selected features,
/// lookups and expanded pair/class data, including failed subtable attempts.
fn parse_gpos_table(d: &[u8], budget: &mut LayoutBudget) -> Option<Kerning> {
    let (lookup_list, feature_indices) = collect_kern_features(d, budget)?;
    let lookup_count = be_u16(d, lookup_list)? as usize;
    let mut parsed_lookups = std::collections::BTreeMap::new();
    let mut parsed_subtables = std::collections::BTreeMap::new();
    let mut lookup_shapes = std::collections::BTreeMap::new();
    let mut seen_features = std::collections::BTreeSet::new();
    let mut kerning = Kerning::default();

    for indices in feature_indices {
        let mut multiplicities = std::collections::BTreeMap::<usize, u32>::new();
        for li in indices {
            budget.spend(1)?;
            let li = usize::from(li);
            if li >= lookup_count {
                continue;
            }
            let Some(lookup_off) =
                off_mul(off(lookup_list, 2)?, li, 2).and_then(|slot| be_u16(d, slot))
            else {
                continue;
            };
            let lookup = off(lookup_list, usize::from(lookup_off))?;
            let parsed = if let Some(&parsed) = parsed_lookups.get(&lookup) {
                parsed
            } else {
                let parsed =
                    parse_kern_lookup(d, lookup, budget, &mut kerning, &mut parsed_subtables).map(
                        |subtables| {
                            if let Some(&index) = lookup_shapes.get(&subtables) {
                                index
                            } else {
                                let index = kerning.lookups.len();
                                lookup_shapes.insert(subtables.clone(), index);
                                kerning.lookups.push(subtables);
                                index
                            }
                        },
                    );
                parsed_lookups.insert(lookup, parsed);
                parsed
            };
            if budget.exhausted() {
                return None;
            }
            if let Some(index) = parsed {
                // Different LookupList indices are distinct positioning
                // actions even when their offsets alias identical bytes.
                *multiplicities.entry(index).or_default() += 1;
            }
        }
        let feature: Vec<_> = multiplicities.into_iter().collect();
        if !feature.is_empty() && seen_features.insert(feature.clone()) {
            let mut expanded_work = 0usize;
            for &(lookup, _) in &feature {
                for &subtable in &kerning.lookups[lookup] {
                    expanded_work =
                        expanded_work.checked_add(kerning.subtables[subtable].ascii_work())?;
                }
            }
            budget.spend(expanded_work)?;
            kerning.features.push(feature);
        }
    }
    Some(kerning)
}

/// Preserve alternative feature records instead of combining their script
/// policies. Duplicate references to one lookup index within a feature apply
/// once; separate indices still accumulate. Shared feature bytes are read once.
fn collect_kern_features(d: &[u8], budget: &mut LayoutBudget) -> Option<(usize, Vec<Vec<u16>>)> {
    budget.spend(1)?;
    let feature_list = usize::from(be_u16_at(d, 0, 6)?);
    let lookup_list = usize::from(be_u16_at(d, 0, 8)?);
    let feature_count = usize::from(be_u16(d, feature_list)?);
    let mut seen_features = std::collections::BTreeSet::new();
    let mut features = Vec::new();
    for i in 0..feature_count {
        budget.spend(1)?;
        let rec = off_mul(off(feature_list, 2)?, i, 6)?;
        let Some(tag) = bytes_at(d, rec, 4) else {
            break;
        };
        if tag != b"kern" {
            continue;
        }
        let Some(offset) = be_u16_at(d, rec, 4) else {
            continue;
        };
        let feature = off(feature_list, usize::from(offset))?;
        if !seen_features.insert(feature) {
            continue;
        }
        let Some(count) = be_u16_at(d, feature, 2) else {
            continue;
        };
        let mut indices = std::collections::BTreeSet::new();
        for j in 0..usize::from(count) {
            budget.spend(1)?;
            let Some(index) = off_mul(off(feature, 4)?, j, 2).and_then(|slot| be_u16(d, slot))
            else {
                break;
            };
            indices.insert(index);
        }
        features.push(indices.into_iter().collect());
    }
    Some((lookup_list, features))
}

fn parse_kern_lookup(
    d: &[u8],
    lookup: usize,
    budget: &mut LayoutBudget,
    kerning: &mut Kerning,
    parsed_subtables: &mut std::collections::BTreeMap<usize, Option<usize>>,
) -> Option<Vec<usize>> {
    let lookup_type = be_u16(d, lookup)?;
    let sub_count = be_u16_at(d, lookup, 4)?;
    if !matches!(lookup_type, 2 | 9) {
        return None;
    }
    let mut seen_subtables = std::collections::BTreeSet::new();
    let mut subtables = Vec::new();
    for s in 0..usize::from(sub_count) {
        budget.spend(1)?;
        let Some(sub_off) = off_mul(off(lookup, 6)?, s, 2).and_then(|slot| be_u16(d, slot)) else {
            break;
        };
        let sub = off(lookup, usize::from(sub_off))?;
        let real_sub = if lookup_type == 9 {
            let Some((2, real_sub)) = resolve_extension(d, sub) else {
                continue;
            };
            real_sub
        } else {
            sub
        };
        if !seen_subtables.insert(real_sub) {
            continue;
        }
        let parsed = if let Some(&parsed) = parsed_subtables.get(&real_sub) {
            parsed
        } else {
            let parsed = parse_pair_subtable_budgeted(d, real_sub, budget).map(|subtable| {
                let index = kerning.subtables.len();
                kerning.subtables.push(subtable);
                index
            });
            parsed_subtables.insert(real_sub, parsed);
            parsed
        };
        if budget.exhausted() {
            return None;
        }
        if let Some(index) = parsed {
            subtables.push(index);
        }
    }
    if subtables.is_empty() {
        None
    } else {
        Some(subtables)
    }
}

// ===========================================================================
// GSUB ligature substitution (vxi.3). Reuses parse_coverage_glyphs +
// resolve_extension + be_u16 + find_table_full. No unsafe/unwrap/panic.
// ===========================================================================

/// One ligature rule: a first glyph (the map key) followed by `components`
/// (the remaining component glyph ids) substitutes to `ligature`.
#[derive(Clone, Debug)]
struct LigRule {
    components: Vec<u16>,
    ligature: u16,
}

/// Parsed GSUB `liga` standard ligatures for a font. Built once via
/// [`Font::gsub_ligatures`]; [`Ligatures::substitute`] applies them.
#[derive(Clone, Debug, Default)]
pub struct Ligatures {
    /// first glyph id -> rules, sorted longest-component-run first.
    rules: std::collections::BTreeMap<u16, Vec<LigRule>>,
}

impl Ligatures {
    /// True when the font defines no standard ligatures.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Glyph ids that begin some ligature rule (the keys of the rule map).
    /// Callers shaping ASCII text use this to prove `substitute` is an identity
    /// for a given string: if no glyph in the string starts a rule, the
    /// substitution is a no-op.
    pub fn rule_start_glyphs(&self) -> impl Iterator<Item = &u16> {
        self.rules.keys()
    }

    /// Total glyph length (first glyph + components) of the longest ligature
    /// rule. Incremental shapers use it as the settle window: an input suffix
    /// shorter than this cannot complete a rule that starts before it, so
    /// decisions before the window are final.
    #[must_use]
    pub fn max_rule_len(&self) -> usize {
        self.rules
            .values()
            .flat_map(|rules| rules.iter().map(|r| r.components.len() + 1))
            .max()
            .unwrap_or(1)
    }

    /// Apply ligature substitution to a glyph-id sequence (greedy longest match),
    /// returning the shaped sequence (which may contain ligature glyph ids that
    /// no single character maps to).
    #[must_use]
    pub fn substitute(&self, gids: &[u16]) -> Vec<u16> {
        self.substitute_with_spans(gids)
            .into_iter()
            .map(|(g, _)| g)
            .collect()
    }

    /// Like [`Ligatures::substitute`] but pairs each output glyph with the number
    /// of input glyphs it consumed (1 for a pass-through, N for an N-component
    /// ligature) — so callers can map a ligature back to its source characters
    /// (e.g. to build a `ToUnicode` entry).
    #[must_use]
    pub fn substitute_with_spans(&self, gids: &[u16]) -> Vec<(u16, usize)> {
        let mut out = Vec::with_capacity(gids.len());
        self.substitute_with_spans_into(gids, &mut out);
        out
    }

    /// Into-scratch [`Ligatures::substitute_with_spans`]: identical decisions
    /// and output, but appends into a caller-owned buffer (cleared first) so
    /// repeat shapers reuse one allocation across runs instead of returning a
    /// fresh `Vec` per call.
    pub fn substitute_with_spans_into(&self, gids: &[u16], out: &mut Vec<(u16, usize)>) {
        out.clear();
        out.reserve(gids.len());
        let mut i = 0;
        while i < gids.len() {
            let mut applied = false;
            if let Some(rules) = self.rules.get(&gids[i]) {
                for r in rules {
                    let n = r.components.len();
                    if i + 1 + n <= gids.len() && gids[i + 1..i + 1 + n] == r.components[..] {
                        out.push((r.ligature, n + 1));
                        i += n + 1;
                        applied = true;
                        break;
                    }
                }
            }
            if !applied {
                out.push((gids[i], 1));
                i += 1;
            }
        }
    }
}

impl Font {
    /// Parse the GSUB `liga` standard-ligature substitutions once.
    ///
    /// Returns empty [`Ligatures`] when the font has no GSUB / no `liga` feature,
    /// the relevant offsets are malformed, or the shared layout budget is
    /// exhausted. A budget refusal never exposes a partially collected feature.
    #[must_use]
    pub fn gsub_ligatures(&self) -> Ligatures {
        self.parse_gsub_ligatures().unwrap_or_default()
    }

    fn parse_gsub_ligatures(&self) -> Option<Ligatures> {
        let (start, length) = find_table_full(&self.data, b"GSUB")?;
        let d = self.data.get(start..off(start, length)?)?;
        parse_gsub_ligature_table(d, &mut LayoutBudget::new())
    }
}

fn parse_gsub_ligature_table(d: &[u8], budget: &mut LayoutBudget) -> Option<Ligatures> {
    let (lookup_list, lookup_indices) = collect_layout_lookups(d, b"liga", budget)?;
    let lookup_count = usize::from(be_u16(d, lookup_list)?);
    let mut seen_lookups = std::collections::BTreeSet::new();
    let mut seen_subtables = std::collections::BTreeSet::new();
    let mut rules: std::collections::BTreeMap<u16, Vec<LigRule>> =
        std::collections::BTreeMap::new();
    for li in lookup_indices {
        budget.spend(1)?;
        let li = usize::from(li);
        if li >= lookup_count {
            continue;
        }
        let Some(lookup_off) =
            off_mul(off(lookup_list, 2)?, li, 2).and_then(|slot| be_u16(d, slot))
        else {
            continue;
        };
        let Some(lookup) = off(lookup_list, usize::from(lookup_off)) else {
            continue;
        };
        if !seen_lookups.insert(lookup) {
            continue;
        }
        let Some(lookup_type) = be_u16(d, lookup) else {
            continue;
        };
        let Some(sub_count) = be_u16_at(d, lookup, 4) else {
            continue;
        };
        if !matches!(lookup_type, 4 | 7) {
            continue;
        }
        for s in 0..usize::from(sub_count) {
            budget.spend(1)?;
            let Some(sub_off) = off_mul(off(lookup, 6)?, s, 2).and_then(|slot| be_u16(d, slot))
            else {
                break;
            };
            let Some(sub) = off(lookup, usize::from(sub_off)) else {
                continue;
            };
            let real = if lookup_type == 7 {
                let Some((4, real)) = resolve_extension(d, sub) else {
                    continue;
                };
                real
            } else {
                sub
            };
            // Re-reading an identical subtable cannot change this reader's
            // greedy first-rule semantics. Deduplicate resolved offsets, so
            // distinct extension wrappers cannot retain the same rules again.
            if !seen_subtables.insert(real) {
                continue;
            }
            let _ = parse_ligature_subst_budgeted(d, real, &mut rules, budget);
            if budget.exhausted() {
                return None;
            }
        }
    }
    // Stable sorting preserves the first authored rule on equal lengths.
    for value in rules.values_mut() {
        value.sort_by_key(|rule| std::cmp::Reverse(rule.components.len()));
    }
    Some(Ligatures { rules })
}

/// Retained for focused malformed-table tests of the tolerant subtable reader.
#[cfg(test)]
fn parse_ligature_subst(
    d: &[u8],
    sub: usize,
    rules: &mut std::collections::BTreeMap<u16, Vec<LigRule>>,
) {
    let _ = parse_ligature_subst_budgeted(d, sub, rules, &mut LayoutBudget::new());
}

/// Parse one Ligature Substitution subtable with the table-wide budget.
fn parse_ligature_subst_budgeted(
    d: &[u8],
    sub: usize,
    rules: &mut std::collections::BTreeMap<u16, Vec<LigRule>>,
    budget: &mut LayoutBudget,
) -> Option<()> {
    budget.spend(1)?;
    if be_u16(d, sub)? != 1 {
        return None;
    }
    let cov_off = usize::from(be_u16_at(d, sub, 2)?);
    let set_count = usize::from(be_u16_at(d, sub, 4)?);
    let coverage = parse_coverage_glyphs_budgeted(d, off(sub, cov_off)?, budget)?;
    let set_offsets = off(sub, 6)?;
    let mut seen_sets = std::collections::BTreeSet::new();
    let mut seen_rules = std::collections::BTreeSet::new();
    let mut work = 0usize;
    for i in 0..set_count {
        budget.spend(1)?;
        work += 1;
        if work > MAX_LAYOUT_GLYPHS {
            return budget.exhaust();
        }
        let Some(first) = coverage.get(i).copied() else {
            continue;
        };
        let Some(set_off) = off_mul(set_offsets, i, 2).and_then(|slot| be_u16(d, slot)) else {
            continue;
        };
        let Some(lig_set) = off(sub, usize::from(set_off)) else {
            continue;
        };
        // The same suffix set may legitimately serve distinct first glyphs.
        if !seen_sets.insert((first, lig_set)) {
            continue;
        }
        let Some(lig_count) = be_u16(d, lig_set) else {
            continue;
        };
        let Some(lig_offsets) = off(lig_set, 2) else {
            continue;
        };
        for j in 0..usize::from(lig_count) {
            budget.spend(1)?;
            work += 1;
            if work > MAX_LAYOUT_GLYPHS {
                return budget.exhaust();
            }
            let Some(lig_off) = off_mul(lig_offsets, j, 2).and_then(|slot| be_u16(d, slot)) else {
                break;
            };
            let Some(lig) = off(lig_set, usize::from(lig_off)) else {
                continue;
            };
            if !seen_rules.insert((first, lig)) {
                continue;
            }
            let Some(lig_glyph) = be_u16(d, lig) else {
                continue;
            };
            let Some(comp_count) = be_u16_at(d, lig, 2) else {
                continue;
            };
            if comp_count == 0 {
                continue;
            }
            let count = usize::from(comp_count - 1);
            let Some(component_base) = off(lig, 4) else {
                continue;
            };
            let Some(component_end) = off_mul(component_base, count, 2) else {
                continue;
            };
            let Some(component_bytes) = d.get(component_base..component_end) else {
                continue;
            };
            // Count retained components, not just the rule that references
            // them. Validate the entire array before allocating; a truncated
            // declaration must not allocate its claimed maximum first.
            budget.spend(count + 1)?;
            let components = component_bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_be_bytes(pair))
                .collect();
            rules.entry(first).or_default().push(LigRule {
                components,
                ligature: lig_glyph,
            });
        }
    }
    Some(())
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod dos_tests {
    use super::{MAX_COVERAGE_GLYPHS, parse_coverage_glyphs};

    fn be(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }

    #[test]
    fn coverage_format2_valid_range_expands() {
        // format=2, rangeCount=1, range [10..=20] at coverage index 0.
        let mut d = Vec::new();
        d.extend_from_slice(&be(2));
        d.extend_from_slice(&be(1));
        d.extend_from_slice(&be(10)); // start
        d.extend_from_slice(&be(20)); // end
        d.extend_from_slice(&be(0)); // startCoverageIndex
        let got = parse_coverage_glyphs(&d, 0).unwrap();
        assert_eq!(got, (10u16..=20).collect::<Vec<_>>());
    }

    #[test]
    fn coverage_format2_overclaiming_table_is_rejected_not_expanded() {
        // Two ranges each spanning 0..=65535 => total 131072 > the glyph ceiling,
        // so the parser must bail (None) instead of grinding billions of inserts.
        let mut d = Vec::new();
        d.extend_from_slice(&be(2));
        d.extend_from_slice(&be(2)); // rangeCount = 2
        for _ in 0..2 {
            d.extend_from_slice(&be(0)); // start
            d.extend_from_slice(&be(0xFFFF)); // end
            d.extend_from_slice(&be(0)); // startCoverageIndex
        }
        assert!(parse_coverage_glyphs(&d, 0).is_none());
        // Sanity: the ceiling is the font-wide glyph limit.
        assert_eq!(MAX_COVERAGE_GLYPHS, 65_536);
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod subset_degradation_tests {
    use super::{
        Font, MISSING_GLYPH_REMAP, be_i16, be_u16, find_table_full, strip_simple_glyph_instructions,
    };

    // The bundled faces ship in-crate under `fmd-font/fonts/`.
    fn cm_regular() -> Font {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fonts/computer-modern/cmunrm.ttf"
        ))
        .expect("read bundled font");
        Font::parse(bytes).expect("parse bundled font")
    }

    fn all_faces() -> Vec<Font> {
        let base = env!("CARGO_MANIFEST_DIR");
        [
            "/fonts/computer-modern/cmunrm.ttf",
            "/fonts/computer-modern/cmunbx.ttf",
            "/fonts/computer-modern/cmunti.ttf",
            "/fonts/computer-modern/cmunbi.ttf",
            "/fonts/computer-modern/cmuntt.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-Bold.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-BoldItalic.ttf",
        ]
        .iter()
        .filter_map(|p| Font::parse(std::fs::read(format!("{base}{p}")).ok()?).ok())
        .collect()
    }

    fn test_remap(font: &Font, pairs: &[(u16, u16)]) -> Vec<u16> {
        let mut new_of = vec![MISSING_GLYPH_REMAP; usize::from(font.num_glyphs).max(1)];
        for &(old, new) in pairs {
            if let Some(slot) = new_of.get_mut(usize::from(old)) {
                *slot = new;
            }
        }
        new_of
    }

    /// `subset_glyphs_with_lookup` must expose exactly the remap
    /// `subset_glyphs` reports as a `BTreeMap` (same font bytes, same
    /// old->new pairs, same absent-glyph semantics) for every face and
    /// glyph-set shape, so the PDF path can consume the dense table without
    /// rebuilding one.
    #[test]
    fn subset_glyphs_with_lookup_matches_btreemap_remap() {
        fn assert_agree(font: &Font, glyphs: &[u16], cmap_chars: &[char]) {
            let (map_bytes, remap) = font
                .subset_glyphs(glyphs, cmap_chars)
                .expect("map-path subset");
            let (dense_bytes, lookup) = font
                .subset_glyphs_with_lookup(glyphs, cmap_chars)
                .expect("dense-path subset");
            assert_eq!(map_bytes, dense_bytes, "font bytes must be identical");
            assert_eq!(
                lookup.len(),
                usize::from(font.num_glyphs).max(1),
                "dense lookup covers every source glyph"
            );
            let mut mapped = 0usize;
            for (old, new) in lookup.iter().enumerate() {
                if *new == MISSING_GLYPH_REMAP {
                    assert!(
                        !remap.contains_key(&(old as u16)),
                        "dense sentinel at {old} must be absent from the map"
                    );
                } else {
                    mapped += 1;
                    assert_eq!(
                        remap.get(&(old as u16)).copied(),
                        Some(*new),
                        "dense entry {old} -> {new} must match the map"
                    );
                }
            }
            assert_eq!(
                remap.len(),
                mapped,
                "map and dense table cover the same glyphs"
            );
            // Ascending old-gid enumeration of the dense table reproduces the
            // BTreeMap iteration order exactly (pdf.rs relied on that order
            // to scatter-build its map_lookup table).
            let dense_pairs: Vec<(u16, u16)> = lookup
                .iter()
                .enumerate()
                .filter(|&(_, &v)| v != MISSING_GLYPH_REMAP)
                .map(|(old, &v)| (old as u16, v))
                .collect();
            let map_pairs: Vec<(u16, u16)> = remap.iter().map(|(&k, &v)| (k, v)).collect();
            assert_eq!(dense_pairs, map_pairs);
        }

        for font in all_faces() {
            let a = font.glyph_index('A');
            let b = font.glyph_index('B');
            let q = font.glyph_index('Q');
            // A composite glyph whose closure must pull in extra component
            // gids beyond the seed (accented Latin in the bundled faces).
            let composite =
                (0..font.num_glyphs).find(|&g| font.is_composite(g) && g != a && g != b && g != q);
            // Empty seed, empty cmap: subset is .notdef-only.
            assert_agree(&font, &[], &[]);
            // Empty seed with a cmap char that maps to .notdef: same.
            assert_agree(&font, &[], &['A', '\u{1D49C}']);
            // Explicit .notdef-only seed.
            assert_agree(&font, &[0], &[]);
            // Plain runs.
            assert_agree(&font, &[a, b, q], &['A', 'B', 'Q']);
            // Out-of-order ids, duplicates, and ids past num_glyphs
            // (which must be ignored exactly as before).
            let over = font.num_glyphs.saturating_add(3);
            assert_agree(
                &font,
                &[over, q, 0, u16::MAX, b, a, a, over],
                &['A', 'B', 'Q'],
            );
            if let Some(comp) = composite {
                assert_agree(&font, &[comp], &[]);
                let (bytes, _) = font.subset_glyphs(&[comp], &[]).expect("composite subset");
                let sub = Font::parse(bytes).expect("composite subset re-parses");
                assert!(
                    sub.num_glyphs > 2,
                    "closure must have pulled components beyond .notdef + the composite"
                );
            }
        }
    }

    fn simple_instruction_len(data: &[u8]) -> Option<usize> {
        let contours = be_i16(data, 0)?;
        if contours < 0 {
            return None;
        }
        let instruction_len_offset = 10usize.checked_add((contours as usize).checked_mul(2)?)?;
        be_u16(data, instruction_len_offset).map(usize::from)
    }

    #[test]
    fn simple_glyph_instruction_stripper_zeroes_length_and_removes_bytes() {
        let mut glyph = Vec::new();
        glyph.extend_from_slice(&1i16.to_be_bytes()); // one contour
        glyph.extend_from_slice(&[0u8; 8]); // bbox
        glyph.extend_from_slice(&0u16.to_be_bytes()); // endPtsOfContours[0]
        glyph.extend_from_slice(&3u16.to_be_bytes()); // instructionLength
        glyph.extend_from_slice(&[0xAA, 0xBB, 0xCC]); // instructions
        glyph.extend_from_slice(&[0x11, 0x22, 0x33]); // flag/coordinate payload

        let stripped = strip_simple_glyph_instructions(&glyph, 1).expect("valid simple glyph");
        assert_eq!(simple_instruction_len(&stripped), Some(0));
        assert_eq!(stripped.len(), glyph.len() - 3);
        assert_eq!(&stripped[stripped.len() - 3..], &[0x11, 0x22, 0x33]);
    }

    #[test]
    fn subset_glyph_bytes_strips_simple_instructions_when_present() {
        let Some((font, gid, original_len)) = all_faces().into_iter().find_map(|font| {
            (1..font.num_glyphs).find_map(|gid| {
                let data = font.glyph_data(gid)?;
                let len = simple_instruction_len(data)?;
                (len > 0).then_some((font.clone(), gid, len))
            })
        }) else {
            eprintln!("skipping: bundled fonts have no hinted simple glyphs");
            return;
        };

        let new_of = test_remap(&font, &[(0u16, 0u16), (gid, 1u16)]);

        let stripped = font
            .subset_glyph_bytes(gid, &new_of)
            .expect("hinted simple glyph should subset");
        assert_eq!(simple_instruction_len(&stripped), Some(0));
        assert_eq!(
            stripped.len(),
            font.glyph_data(gid).expect("original glyph").len() - original_len
        );
    }

    #[test]
    fn subset_hmtx_preserves_true_left_side_bearings() {
        let (font, ch, old_gid, old_lsb) = all_faces()
            .into_iter()
            .find_map(|font| {
                (33u8..=126).find_map(|byte| {
                    let ch = char::from(byte);
                    let gid = font.glyph_index(ch);
                    let lsb = font.left_side_bearing(gid);
                    (gid != 0 && lsb != 0).then_some((font.clone(), ch, gid, lsb))
                })
            })
            .expect("at least one bundled printable glyph has a nonzero lsb");

        let (bytes, remap) = font
            .subset_glyphs(&[old_gid], &[ch])
            .expect("subset with nonzero-lsb glyph");
        let subset = Font::parse(bytes).expect("subset re-parses");
        let new_gid = remap[&old_gid];
        assert_eq!(subset.left_side_bearing(new_gid), old_lsb);
    }

    #[test]
    fn html_subset_carries_verbatim_os2_while_pdf_subset_stays_lean() {
        // Chromium's OpenType sanitizer (OTS) rejects web fonts without an
        // `OS/2` table ("OS/2: missing required table"), silently downgrading
        // HTML previews to system fonts. The HTML path (`subset`) must carry
        // the source table verbatim; the PDF path (`subset_glyphs`) must keep
        // omitting it so embedded font streams and golden PDFs stay identical.
        for font in all_faces() {
            let (src_off, src_len) = find_table_full(&font.data, b"OS/2")
                .expect("every bundled face carries an OS/2 table");
            let src_os2 = font.data[src_off..src_off + src_len].to_vec();

            let html_bytes = font.subset(&['A', 'b']).expect("html subset");
            let html_font = Font::parse(html_bytes).expect("html subset re-parses");
            let (o, l) = find_table_full(&html_font.data, b"OS/2")
                .expect("html subset must keep OS/2 for browser sanitizers");
            assert_eq!(
                &html_font.data[o..o + l],
                &src_os2[..],
                "OS/2 must be copied verbatim"
            );

            let gid = font.glyph_index('A');
            assert_ne!(gid, 0, "bundled faces must map 'A'");
            let (pdf_bytes, _) = font.subset_glyphs(&[gid], &['A']).expect("pdf subset");
            assert!(
                find_table_full(&pdf_bytes, b"OS/2").is_none(),
                "pdf subset must not grow an OS/2 table (golden bytes)"
            );
            assert!(Font::parse(pdf_bytes).is_ok());
        }
    }

    #[test]
    fn subset_skips_cmap_char_whose_glyph_is_absent_from_the_set() {
        // `subset_glyphs` takes the glyph set explicitly but builds the cmap from
        // `cmap_chars`. A cmap char whose glyph is not in the set must be skipped,
        // not abort the whole subset (which would deny an otherwise-usable font).
        let font = cm_regular();
        let g_b = font.glyph_index('B');
        assert_ne!(g_b, 0, "test font must map 'B'");
        // Provide only B's glyph, but ask the cmap to also map 'A' (absent).
        let out = font.subset_glyphs(&[g_b], &['A', 'B']);
        let (bytes, _) = out.expect("un-subsettable cmap char must be skipped, not abort");
        // The produced subset must still be a parseable font.
        assert!(Font::parse(bytes).is_ok());
    }

    #[test]
    fn simple_instruction_len_rejects_composite_data() {
        // The helper reads numberOfContours first; a negative count (composite)
        // has no simple-glyph instruction stream to measure.
        assert_eq!(simple_instruction_len(&(-1i16).to_be_bytes()), None);
    }

    #[test]
    fn subset_glyph_bytes_substitutes_notdef_for_a_missing_component() {
        // A composite whose component is not in `new_of` (a malformed out-of-range
        // component gid) must be substituted with `.notdef`, not abort.
        let (font, comp) = all_faces()
            .into_iter()
            .find_map(|f| {
                (1..f.num_glyphs)
                    .find(|&g| f.is_composite(g))
                    .map(|g| (f, g))
            })
            .expect("at least one bundled face has a composite glyph");
        // Map .notdef and the composite itself, but NONE of its components, so the
        // component lookup misses and must fall back to gid 0.
        let new_of = test_remap(&font, &[(0u16, 0u16), (comp, 1u16)]);
        let bytes = font
            .subset_glyph_bytes(comp, &new_of)
            .expect("missing component must be substituted, not abort");
        assert!(!bytes.is_empty(), "a composite glyph is non-empty");
    }
}

#[cfg(test)]
#[cfg_attr(coverage_nightly, coverage(off))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod synthetic_font_tests {
    use super::*;

    // --- byte-level builders ------------------------------------------------

    fn push16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_i16(out: &mut Vec<u8>, v: i16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    /// Assemble an sfnt file. The directory records each table's real length;
    /// truncation tests chop bytes off the end of the returned file afterwards
    /// (the directory keeps claiming the full length, exactly like a damaged
    /// or malicious font would).
    fn sfnt(magic: u32, tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        push32(&mut out, magic);
        push16(&mut out, u16::try_from(tables.len()).unwrap());
        out.extend_from_slice(&[0u8; 6]); // search fields: unread by the parser
        let mut offset = 12 + tables.len() * 16;
        let mut body = Vec::new();
        for (tag, bytes) in tables {
            out.extend_from_slice(&tag[..]);
            push32(&mut out, 0); // checksum: unread by the parser
            push32(&mut out, u32::try_from(offset).unwrap());
            push32(&mut out, u32::try_from(bytes.len()).unwrap());
            offset += bytes.len();
            body.extend_from_slice(bytes);
        }
        out.extend_from_slice(&body);
        out
    }

    fn head_table(upem: u16, loca_long: bool) -> Vec<u8> {
        let mut t = vec![0u8; 54];
        t[18..20].copy_from_slice(&upem.to_be_bytes());
        t[50..52].copy_from_slice(&u16::from(loca_long).to_be_bytes());
        t
    }

    fn maxp_table(num_glyphs: u16) -> Vec<u8> {
        let mut t = vec![0u8; 6];
        t[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
        t
    }

    fn hhea_table(num_h_metrics: u16) -> Vec<u8> {
        let mut t = vec![0u8; 36];
        t[4..6].copy_from_slice(&700i16.to_be_bytes());
        t[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        t[8..10].copy_from_slice(&50i16.to_be_bytes());
        t[34..36].copy_from_slice(&num_h_metrics.to_be_bytes());
        t
    }

    fn hmtx_long(metrics: &[(u16, i16)]) -> Vec<u8> {
        let mut t = Vec::new();
        for &(aw, lsb) in metrics {
            push16(&mut t, aw);
            push_i16(&mut t, lsb);
        }
        t
    }

    /// A complete `cmap` table holding one format-4 `(3,1)` subtable built from
    /// raw `(endCode, startCode, idDelta, idRangeOffset)` segments, followed by
    /// `glyph_id_array` bytes.
    fn cmap4_table(segs: &[(u16, u16, u16, u16)], glyph_id_array: &[u8]) -> Vec<u8> {
        let seg_count = segs.len();
        let mut t = Vec::new();
        push16(&mut t, 0); // version
        push16(&mut t, 1); // numTables
        push16(&mut t, 3); // platformID (Windows)
        push16(&mut t, 1); // encodingID (Unicode BMP)
        push32(&mut t, 12); // subtable offset
        push16(&mut t, 4); // format
        push16(
            &mut t,
            u16::try_from(16 + seg_count * 8 + glyph_id_array.len()).unwrap(),
        );
        push16(&mut t, 0); // language
        push16(&mut t, u16::try_from(seg_count * 2).unwrap()); // segCountX2
        push16(&mut t, 0); // searchRange (unread)
        push16(&mut t, 0); // entrySelector (unread)
        push16(&mut t, 0); // rangeShift (unread)
        for &(end, _, _, _) in segs {
            push16(&mut t, end);
        }
        push16(&mut t, 0); // reservedPad
        for &(_, start, _, _) in segs {
            push16(&mut t, start);
        }
        for &(_, _, delta, _) in segs {
            push16(&mut t, delta);
        }
        for &(_, _, _, iro) in segs {
            push16(&mut t, iro);
        }
        t.extend_from_slice(glyph_id_array);
        t
    }

    /// A format-4 cmap mapping each ascending `(code, gid)` pair via its own
    /// delta-only segment, plus the mandatory final 0xFFFF segment.
    fn cmap4_simple(map: &[(u16, u16)]) -> Vec<u8> {
        let mut segs: Vec<(u16, u16, u16, u16)> = map
            .iter()
            .map(|&(code, gid)| (code, code, gid.wrapping_sub(code), 0))
            .collect();
        segs.push((0xFFFF, 0xFFFF, 1, 0));
        cmap4_table(&segs, &[])
    }

    /// A complete `cmap` table holding one format-12 `(3,10)` subtable.
    fn cmap12_table(groups: &[(u32, u32, u32)]) -> Vec<u8> {
        let mut t = Vec::new();
        push16(&mut t, 0); // version
        push16(&mut t, 1); // numTables
        push16(&mut t, 3); // platformID (Windows)
        push16(&mut t, 10); // encodingID (Unicode full repertoire)
        push32(&mut t, 12); // subtable offset
        push16(&mut t, 12); // format
        push16(&mut t, 0); // reserved
        push32(&mut t, u32::try_from(16 + groups.len() * 12).unwrap());
        push32(&mut t, 0); // language
        push32(&mut t, u32::try_from(groups.len()).unwrap());
        for &(start, end, gid) in groups {
            push32(&mut t, start);
            push32(&mut t, end);
            push32(&mut t, gid);
        }
        t
    }

    fn base_tables(
        num_glyphs: u16,
        num_h_metrics: u16,
        upem: u16,
        hmtx: Vec<u8>,
        cmap: Vec<u8>,
    ) -> Vec<(&'static [u8; 4], Vec<u8>)> {
        vec![
            (b"head", head_table(upem, false)),
            (b"maxp", maxp_table(num_glyphs)),
            (b"hhea", hhea_table(num_h_metrics)),
            (b"hmtx", hmtx),
            (b"cmap", cmap),
        ]
    }

    fn parse(tables: &[(&[u8; 4], Vec<u8>)]) -> Font {
        Font::parse(sfnt(0x0001_0000, tables)).expect("synthetic font parses")
    }

    // --- glyph builders -------------------------------------------------

    const ARGW: u16 = 0x0001; // ARG_1_AND_2_ARE_WORDS
    const WHS: u16 = 0x0008; // WE_HAVE_A_SCALE
    const MORE: u16 = 0x0020; // MORE_COMPONENTS
    const XYS: u16 = 0x0040; // WE_HAVE_AN_X_AND_Y_SCALE
    const TWO: u16 = 0x0080; // WE_HAVE_A_TWO_BY_TWO
    const INSTR: u16 = 0x0100; // WE_HAVE_INSTRUCTIONS

    /// A composite glyph: each record is `(flags, component gid, arg/scale
    /// payload)`; `trailer` bytes follow the last record.
    fn composite_glyph(bbox: [i16; 4], records: &[(u16, u16, &[u8])], trailer: &[u8]) -> Vec<u8> {
        let mut g = Vec::new();
        push_i16(&mut g, -1);
        for v in bbox {
            push_i16(&mut g, v);
        }
        for &(flags, gid, payload) in records {
            push16(&mut g, flags);
            push16(&mut g, gid);
            g.extend_from_slice(payload);
        }
        g.extend_from_slice(trailer);
        g
    }

    /// A minimal valid hint-free simple glyph (16 bytes).
    fn simple_glyph16() -> Vec<u8> {
        let mut g = Vec::new();
        push_i16(&mut g, 1); // numberOfContours
        g.extend_from_slice(&[0u8; 8]); // bbox
        push16(&mut g, 0); // endPtsOfContours[0]
        push16(&mut g, 0); // instructionLength
        g.extend_from_slice(&[0x01, 0x00]); // flag + coordinate payload
        g
    }

    /// Glyph zoo: 0 empty, 1 bare simple stub, 2/3/4 composites using the three
    /// transform payload sizes, 5 valid simple, 6 word-args + MORE chain,
    /// 7 MORE record ending exactly at the glyph end, 8 overlong instruction
    /// claim, 9 component gid past numGlyphs, 10 trailing junk after the last
    /// record, 11 transform payload overrunning the glyph, 12 valid composite
    /// instructions.
    fn zoo_font() -> Font {
        let glyphs: Vec<Vec<u8>> = vec![
            Vec::new(),
            1i16.to_be_bytes().to_vec(),
            composite_glyph([1, 2, 3, 4], &[(WHS, 5, &[0, 0, 0x40, 0])], &[]),
            composite_glyph([0; 4], &[(XYS, 5, &[0, 0, 0x40, 0, 0x40, 0])], &[]),
            composite_glyph(
                [0; 4],
                &[(TWO, 5, &[0, 0, 0x40, 0, 0, 0, 0, 0, 0x40, 0])],
                &[],
            ),
            simple_glyph16(),
            composite_glyph(
                [0; 4],
                &[(ARGW | MORE, 2, &[0, 0, 0, 0]), (0, 3, &[0, 0])],
                &[],
            ),
            composite_glyph([0; 4], &[(MORE, 5, &[0, 0])], &[]),
            composite_glyph([0; 4], &[(INSTR, 5, &[0, 0])], &[0xFF, 0xFF]),
            composite_glyph([0; 4], &[(0, 900, &[0, 0])], &[]),
            composite_glyph([0; 4], &[(MORE, 5, &[0, 0])], &[0, 0]),
            composite_glyph([0; 4], &[(TWO, 5, &[0, 0, 0x40, 0])], &[]),
            composite_glyph([0; 4], &[(INSTR, 5, &[0, 0])], &[0x00, 0x02, 0xAA, 0xBB]),
        ];
        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        push16(&mut loca, 0);
        for g in &glyphs {
            glyf.extend_from_slice(g);
            push16(&mut loca, u16::try_from(glyf.len() / 2).unwrap());
        }
        let metrics: Vec<(u16, i16)> = (0..13u16).map(|g| (500 + g, g as i16)).collect();
        let mut tables = base_tables(13, 13, 1000, hmtx_long(&metrics), cmap4_simple(&[]));
        tables.push((b"loca", loca));
        tables.push((b"glyf", glyf));
        parse(&tables)
    }

    /// One composite glyph whose loca/glyf directory claims 16 bytes while the
    /// file physically ends after `keep` of them.
    fn truncated_composite_font(keep: usize) -> Font {
        let glyph = composite_glyph([0; 4], &[(0, 5, &[0, 0])], &[]);
        assert_eq!(glyph.len(), 16);
        let mut loca = Vec::new();
        push16(&mut loca, 0);
        push16(&mut loca, 8);
        let mut tables = base_tables(1, 1, 1000, hmtx_long(&[(500, 0)]), cmap4_simple(&[]));
        tables.push((b"loca", loca));
        tables.push((b"glyf", glyph));
        let mut bytes = sfnt(0x0001_0000, &tables);
        bytes.truncate(bytes.len() - (16 - keep));
        Font::parse(bytes).expect("glyf payload is lazily read")
    }

    /// A `kern` table with one version-0 format-0 horizontal subtable.
    fn kern0_table(pairs: &[(u16, u16, i16)]) -> Vec<u8> {
        let mut t = Vec::new();
        push16(&mut t, 0); // version
        push16(&mut t, 1); // nTables
        push16(&mut t, 0); // subtable version
        push16(&mut t, u16::try_from(14 + pairs.len() * 6).unwrap()); // length
        push16(&mut t, 0x0001); // coverage: horizontal, format 0
        push16(&mut t, u16::try_from(pairs.len()).unwrap()); // nPairs
        t.extend_from_slice(&[0u8; 6]); // search fields (unread)
        for &(l, r, v) in pairs {
            push16(&mut t, l);
            push16(&mut t, r);
            push_i16(&mut t, v);
        }
        t
    }

    /// Raw GPOS table: a `kern` feature routing through an Extension (type 9)
    /// lookup to a Pair Adjustment format-1 subtable holding (5, 6) -> -40.
    fn gpos_table(ext_format: u16, ext_type: u16, lookup_index: u16, pos_format: u16) -> Vec<u8> {
        let mut g = Vec::new();
        push32(&mut g, 0x0001_0000); // version
        push16(&mut g, 0); // scriptList (unread)
        push16(&mut g, 10); // featureList
        push16(&mut g, 24); // lookupList
        // FeatureList @10
        push16(&mut g, 1); // featureCount
        g.extend_from_slice(b"kern");
        push16(&mut g, 8); // feature @ featureList+8
        // Feature @18
        push16(&mut g, 0); // featureParams
        push16(&mut g, 1); // lookupIndexCount
        push16(&mut g, lookup_index);
        // LookupList @24
        push16(&mut g, 1); // lookupCount
        push16(&mut g, 4); // lookup @ lookupList+4
        // Lookup @28: Extension Positioning
        push16(&mut g, 9); // lookupType
        push16(&mut g, 0); // lookupFlag
        push16(&mut g, 1); // subTableCount
        push16(&mut g, 8); // subtable @ lookup+8
        // Extension @36
        push16(&mut g, ext_format);
        push16(&mut g, ext_type);
        push32(&mut g, 8); // wrapped subtable @ 36+8
        // PairPos @44
        push16(&mut g, pos_format);
        push16(&mut g, 18); // coverage @ 44+18
        push16(&mut g, 0x0004); // valueFormat1: X_ADVANCE
        push16(&mut g, 0); // valueFormat2
        push16(&mut g, 1); // pairSetCount
        push16(&mut g, 12); // pair set @ 44+12
        // PairSet @56
        push16(&mut g, 1); // pairValueCount
        push16(&mut g, 6); // secondGlyph
        push_i16(&mut g, -40); // xAdvance
        // Coverage @62
        push16(&mut g, 1);
        push16(&mut g, 1);
        push16(&mut g, 5);
        assert_eq!(g.len(), 68);
        g
    }

    /// Attach raw GPOS bytes (as the last table, so shortened tables truncate
    /// the file) and parse its kerning.
    fn gpos_kerning_of(table: Vec<u8>) -> Kerning {
        let mut tables = base_tables(
            2,
            2,
            1000,
            hmtx_long(&[(600, 0), (600, 0)]),
            cmap4_simple(&[]),
        );
        tables.push((b"GPOS", table));
        parse(&tables).gpos_kerning()
    }

    fn gpos_font(ext_format: u16, ext_type: u16, lookup_index: u16, pos_format: u16) -> Kerning {
        gpos_kerning_of(gpos_table(ext_format, ext_type, lookup_index, pos_format))
    }

    /// Each lookup contains ordered format-1 subtables defining (5, 6).
    /// All lookup headers precede their bodies so aliases can share later data.
    fn multi_lookup_gpos(features: &[Vec<u16>], adjustments: &[Vec<i16>]) -> Vec<u8> {
        let mut g = vec![0u8; 10];
        g[..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        g[6..8].copy_from_slice(&10u16.to_be_bytes());
        push16(&mut g, u16::try_from(features.len()).unwrap());
        for _ in features {
            g.extend_from_slice(b"kern");
            push16(&mut g, 0);
        }
        for (i, feature) in features.iter().enumerate() {
            let position = 12 + i * 6 + 4;
            let offset = u16::try_from(g.len() - 10).unwrap();
            g[position..position + 2].copy_from_slice(&offset.to_be_bytes());
            push16(&mut g, 0);
            push16(&mut g, u16::try_from(feature.len()).unwrap());
            for &index in feature {
                push16(&mut g, index);
            }
        }
        let lookup_list = g.len();
        g[8..10].copy_from_slice(&u16::try_from(lookup_list).unwrap().to_be_bytes());
        push16(&mut g, u16::try_from(adjustments.len()).unwrap());
        g.resize(g.len() + adjustments.len() * 2, 0);
        let mut headers = Vec::new();
        for (i, values) in adjustments.iter().enumerate() {
            let lookup = g.len();
            let position = lookup_list + 2 + i * 2;
            g[position..position + 2]
                .copy_from_slice(&u16::try_from(lookup - lookup_list).unwrap().to_be_bytes());
            headers.push(lookup);
            push16(&mut g, 2);
            push16(&mut g, 0);
            push16(&mut g, u16::try_from(values.len()).unwrap());
            g.resize(g.len() + values.len() * 2, 0);
        }
        for (&lookup, values) in headers.iter().zip(adjustments) {
            for (i, &value) in values.iter().enumerate() {
                let subtable = g.len();
                let position = lookup + 6 + i * 2;
                g[position..position + 2]
                    .copy_from_slice(&u16::try_from(subtable - lookup).unwrap().to_be_bytes());
                g.extend_from_slice(&gpos_table(1, 2, 0, 1)[44..]);
                g[subtable + 16..subtable + 18].copy_from_slice(&value.to_be_bytes());
            }
        }
        g
    }

    fn test_lookup_offset(g: &[u8], index: usize) -> usize {
        let list = usize::from(be_u16(g, 8).unwrap());
        list + usize::from(be_u16(g, list + 2 + index * 2).unwrap())
    }

    fn assert_gpos_pair_and_ascii(kerning: &Kerning, expected: i16) {
        assert_eq!(kerning.pair(5, 6), expected);
        let mut values = Vec::new();
        kerning.for_each_ascii_pair(u16::from, |l, r, v| values.push((l, r, v)));
        if expected == 0 {
            assert!(values.is_empty());
        } else {
            assert_eq!(values, [(5, 6, expected)]);
        }
    }

    /// Raw GSUB table: a `liga` feature routing through an Extension (type 7)
    /// lookup to a LigatureSubst with (10,11,12)->99 and (10,11)->77.
    fn gsub_table(ext_format: u16, ext_type: u16, lookup_index: u16) -> Vec<u8> {
        let mut g = Vec::new();
        push32(&mut g, 0x0001_0000);
        push16(&mut g, 0); // scriptList (unread)
        push16(&mut g, 10); // featureList
        push16(&mut g, 24); // lookupList
        // FeatureList @10
        push16(&mut g, 1);
        g.extend_from_slice(b"liga");
        push16(&mut g, 8); // feature @18
        // Feature @18
        push16(&mut g, 0);
        push16(&mut g, 1);
        push16(&mut g, lookup_index);
        // LookupList @24
        push16(&mut g, 1);
        push16(&mut g, 4); // lookup @28
        // Lookup @28: Extension Substitution
        push16(&mut g, 7);
        push16(&mut g, 0);
        push16(&mut g, 1);
        push16(&mut g, 8); // subtable @36
        // Extension @36
        push16(&mut g, ext_format);
        push16(&mut g, ext_type);
        push32(&mut g, 8); // wrapped subtable @44
        // LigatureSubst @44
        push16(&mut g, 1); // substFormat
        push16(&mut g, 28); // coverage @ 44+28
        push16(&mut g, 1); // ligSetCount
        push16(&mut g, 8); // ligature set @ 44+8
        // LigatureSet @52
        push16(&mut g, 2); // ligatureCount
        push16(&mut g, 6); // ligature @ 52+6
        push16(&mut g, 14); // ligature @ 52+14
        // Ligature @58: components (10, 11, 12) -> 99
        push16(&mut g, 99);
        push16(&mut g, 3);
        push16(&mut g, 11);
        push16(&mut g, 12);
        // Ligature @66: components (10, 11) -> 77
        push16(&mut g, 77);
        push16(&mut g, 2);
        push16(&mut g, 11);
        // Coverage @72
        push16(&mut g, 1);
        push16(&mut g, 1);
        push16(&mut g, 10);
        assert_eq!(g.len(), 78);
        g
    }

    /// Attach raw GSUB bytes (as the last table) and parse its ligatures.
    fn gsub_ligatures_of(table: Vec<u8>) -> Ligatures {
        let mut tables = base_tables(
            2,
            2,
            1000,
            hmtx_long(&[(600, 0), (600, 0)]),
            cmap4_simple(&[]),
        );
        tables.push((b"GSUB", table));
        parse(&tables).gsub_ligatures()
    }

    fn gsub_font(ext_format: u16, ext_type: u16, lookup_index: u16) -> Ligatures {
        gsub_ligatures_of(gsub_table(ext_format, ext_type, lookup_index))
    }

    // --- parse errors and magics ---------------------------------------

    #[test]
    fn parse_error_variants_and_display_messages() {
        assert_eq!(Font::parse(Vec::new()).err(), Some(FontError::Truncated));
        assert_eq!(
            Font::parse(vec![0x00, 0x02, 0x00, 0x00]).err(),
            Some(FontError::BadMagic)
        );

        // Required tables are demanded in a fixed order.
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
        let steps: [(&'static [u8; 4], &'static str, Vec<u8>); 4] = [
            (b"head", "head", head_table(1000, false)),
            (b"maxp", "maxp", maxp_table(1)),
            (b"hhea", "hhea", hhea_table(1)),
            (b"hmtx", "hmtx", hmtx_long(&[(500, 0)])),
        ];
        for (tag, name, table) in steps {
            assert_eq!(
                Font::parse(sfnt(0x0001_0000, &tables)).err(),
                Some(FontError::MissingTable(name))
            );
            tables.push((tag, table));
        }
        assert_eq!(
            Font::parse(sfnt(0x0001_0000, &tables)).err(),
            Some(FontError::MissingTable("cmap"))
        );

        // A cmap with only a Mac record and an unsupported-format Windows
        // record has no usable Unicode subtable.
        let mut bad_cmap = Vec::new();
        push16(&mut bad_cmap, 0);
        push16(&mut bad_cmap, 2);
        push16(&mut bad_cmap, 1); // platform 1 (Macintosh): not Unicode
        push16(&mut bad_cmap, 0);
        push32(&mut bad_cmap, 20);
        push16(&mut bad_cmap, 3); // (3,1) but pointing at a format-6 subtable
        push16(&mut bad_cmap, 1);
        push32(&mut bad_cmap, 20);
        push16(&mut bad_cmap, 6); // subtable @20: format 6 (unsupported)
        tables.push((b"cmap", bad_cmap));
        assert_eq!(
            Font::parse(sfnt(0x0001_0000, &tables)).err(),
            Some(FontError::NoUnicodeCmap)
        );

        // All tables found, but the file ends before head's unitsPerEm.
        let short_head: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"maxp", maxp_table(1)),
            (b"hhea", hhea_table(1)),
            (b"hmtx", hmtx_long(&[(500, 0)])),
            (b"cmap", cmap4_simple(&[])),
            (b"head", vec![0u8; 10]),
        ];
        assert_eq!(
            Font::parse(sfnt(0x0001_0000, &short_head)).err(),
            Some(FontError::Truncated)
        );

        assert_eq!(
            FontError::BadMagic.to_string(),
            "not a TrueType/OpenType font"
        );
        assert_eq!(
            FontError::MissingTable("hhea").to_string(),
            "missing required font table: hhea"
        );
        assert_eq!(FontError::Truncated.to_string(), "font data is truncated");
        assert_eq!(
            FontError::NoUnicodeCmap.to_string(),
            "no usable Unicode cmap (format 4/12)"
        );
    }

    #[test]
    fn parse_accepts_true_and_otto_magics() {
        let tables = base_tables(
            3,
            3,
            2048,
            hmtx_long(&[(500, 1), (510, 2), (520, 3)]),
            cmap4_simple(&[(0x41, 1)]),
        );
        let t = Font::parse(sfnt(0x7472_7565, &tables)).expect("'true' magic parses");
        assert_eq!(t.units_per_em, 2048);
        assert_eq!(t.num_glyphs, 3);
        assert_eq!(t.ascent, 700);
        assert_eq!(t.descent, -200);
        assert_eq!(t.line_gap, 50);
        assert_eq!(t.glyph_index('A'), 1);

        // CFF-flavored fonts parse for metrics but expose no glyf outlines.
        let o = Font::parse(sfnt(0x4F54_544F, &tables)).expect("'OTTO' magic parses");
        assert!(!o.has_glyf_outlines());
        assert_eq!(o.subset(&['A']), None);
        assert_eq!(o.glyph_bbox(1), None);
        assert_eq!(o.glyph_data(1), None);
        assert!(!o.is_composite(1));
        assert!(o.glyph_components(1).is_empty());
    }

    // --- hmtx edges -------------------------------------------------------

    #[test]
    fn left_side_bearing_reads_trailing_run_and_zero_metrics() {
        // 3 glyphs, 1 long metric: gid 0 keeps (advance, lsb); gids 1..2 share
        // the last advance but read their own trailing i16 lsb.
        let mut hmtx = hmtx_long(&[(500, 50)]);
        push_i16(&mut hmtx, -7);
        push_i16(&mut hmtx, 33);
        let font = parse(&base_tables(3, 1, 1000, hmtx, cmap4_simple(&[])));
        assert_eq!(font.left_side_bearing(0), 50);
        assert_eq!(font.left_side_bearing(1), -7);
        assert_eq!(font.left_side_bearing(2), 33);
        assert_eq!(font.advance_width(0), 500);
        assert_eq!(font.advance_width(2), 500);

        // A face declaring zero hMetrics reports zero bearings.
        let font0 = parse(&base_tables(1, 0, 1000, Vec::new(), cmap4_simple(&[])));
        assert_eq!(font0.left_side_bearing(0), 0);
    }

    // --- legacy kern --------------------------------------------------------

    #[test]
    fn legacy_kern_pair_and_char_kerning() {
        let pairs = [(1u16, 2u16, -30i16), (1, 3, 15), (4, 1, 7)];
        let metrics: Vec<(u16, i16)> = (0..8u16).map(|g| (600 + g, 0)).collect();
        let mut tables = base_tables(
            8,
            8,
            1000,
            hmtx_long(&metrics),
            cmap4_simple(&[(0x41, 1), (0x56, 2)]),
        );
        tables.push((b"kern", kern0_table(&pairs)));
        let font = parse(&tables);
        assert_eq!(font.kerning_between_glyphs(1, 2), -30);
        assert_eq!(font.kerning_between_glyphs(1, 3), 15);
        assert_eq!(font.kerning_between_glyphs(4, 1), 7);
        assert_eq!(font.kerning_between_glyphs(2, 1), 0);
        assert_eq!(font.kerning_between_glyphs(1, 4), 0);
        assert_eq!(font.kerning('A', 'V'), -30);
        assert_eq!(font.kerning_1000('A', 'V'), -30); // upem == 1000
        assert_eq!(font.advance_1000('A'), 601);

        // unitsPerEm == 0 short-circuits both per-mille scalers.
        let mut zero = base_tables(
            8,
            8,
            0,
            hmtx_long(&metrics),
            cmap4_simple(&[(0x41, 1), (0x56, 2)]),
        );
        zero.push((b"kern", kern0_table(&pairs)));
        let z = parse(&zero);
        assert_eq!(z.units_per_em, 0);
        assert_eq!(z.advance_1000('A'), 0);
        assert_eq!(z.kerning_1000('A', 'V'), 0);
    }

    #[test]
    fn legacy_kern_skips_short_vertical_minimum_and_format2_subtables() {
        let mut k = Vec::new();
        push16(&mut k, 0); // version
        push16(&mut k, 5); // nTables
        // horizontal format 0 but length < 14: skipped
        push16(&mut k, 0);
        push16(&mut k, 10);
        push16(&mut k, 0x0001);
        k.extend_from_slice(&[0u8; 4]);
        // vertical (horizontal bit clear)
        push16(&mut k, 0);
        push16(&mut k, 14);
        push16(&mut k, 0x0000);
        k.extend_from_slice(&[0u8; 8]);
        // minimum-values bit set
        push16(&mut k, 0);
        push16(&mut k, 14);
        push16(&mut k, 0x0003);
        k.extend_from_slice(&[0u8; 8]);
        // format 2
        push16(&mut k, 0);
        push16(&mut k, 14);
        push16(&mut k, 0x0201);
        k.extend_from_slice(&[0u8; 8]);
        // the real horizontal format-0 subtable
        push16(&mut k, 0);
        push16(&mut k, 20);
        push16(&mut k, 0x0001);
        push16(&mut k, 1); // nPairs
        k.extend_from_slice(&[0u8; 6]);
        push16(&mut k, 3);
        push16(&mut k, 4);
        push_i16(&mut k, -11);

        let mut tables = base_tables(8, 1, 1000, hmtx_long(&[(600, 0)]), cmap4_simple(&[]));
        tables.push((b"kern", k));
        let font = parse(&tables);
        assert_eq!(font.kerning_between_glyphs(3, 4), -11);
        assert_eq!(font.kerning_between_glyphs(3, 5), 0);
    }

    #[test]
    fn legacy_kern_rejects_malformed_table_headers() {
        fn kern_font(kern: Vec<u8>) -> Font {
            let mut tables = base_tables(8, 1, 1000, hmtx_long(&[(600, 0)]), cmap4_simple(&[]));
            tables.push((b"kern", kern));
            parse(&tables)
        }
        // Table version != 0 (e.g. AAT kern 1.0): ignored entirely.
        let mut v1 = kern0_table(&[(1, 2, -30)]);
        v1[0..2].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(kern_font(v1).kerning_between_glyphs(1, 2), 0);

        // A zero-length subtable would never advance: bail.
        let mut zero_len = Vec::new();
        push16(&mut zero_len, 0);
        push16(&mut zero_len, 2);
        push16(&mut zero_len, 0); // subtable version
        push16(&mut zero_len, 0); // length 0
        push16(&mut zero_len, 0x0000); // vertical, so the format match misses
        zero_len.extend_from_slice(&[0u8; 8]);
        assert_eq!(kern_font(zero_len).kerning_between_glyphs(1, 2), 0);

        // nTables claims a second subtable beyond the table end.
        let mut walk_off = Vec::new();
        push16(&mut walk_off, 0);
        push16(&mut walk_off, 2);
        push16(&mut walk_off, 0);
        push16(&mut walk_off, 14);
        push16(&mut walk_off, 0x0000); // vertical: skipped
        walk_off.extend_from_slice(&[0u8; 8]);
        assert_eq!(kern_font(walk_off).kerning_between_glyphs(1, 2), 0);

        // Subtable length overrunning the kern table itself.
        let mut overlong = Vec::new();
        push16(&mut overlong, 0);
        push16(&mut overlong, 1);
        push16(&mut overlong, 0);
        push16(&mut overlong, 200); // sub_end > table_end
        push16(&mut overlong, 0x0001);
        overlong.extend_from_slice(&[0u8; 8]);
        assert_eq!(kern_font(overlong).kerning_between_glyphs(1, 2), 0);

        // nPairs needing more bytes than the subtable declares.
        let mut hungry = Vec::new();
        push16(&mut hungry, 0);
        push16(&mut hungry, 1);
        push16(&mut hungry, 0);
        push16(&mut hungry, 20); // room for exactly one pair
        push16(&mut hungry, 0x0001);
        push16(&mut hungry, 3); // nPairs 3: needs 18 pair bytes, has 6
        hungry.extend_from_slice(&[0u8; 12]);
        assert_eq!(kern_font(hungry).kerning_between_glyphs(1, 2), 0);

        // A single skipped subtable: the walk ends without a match.
        let mut vertical_only = Vec::new();
        push16(&mut vertical_only, 0);
        push16(&mut vertical_only, 1);
        push16(&mut vertical_only, 0);
        push16(&mut vertical_only, 14);
        push16(&mut vertical_only, 0x0000);
        vertical_only.extend_from_slice(&[0u8; 8]);
        assert_eq!(kern_font(vertical_only).kerning_between_glyphs(1, 2), 0);
    }

    #[test]
    fn legacy_kern_truncated_pair_records_kern_to_zero() {
        // kern is the last table; its directory claims 4 pair records but the
        // file ends inside them, so binary-search probes hit EOF and yield 0.
        // chop 10 leaves record 2's left glyph readable (right glyph missing);
        // chop 16 removes even the left glyph of the probed record.
        let pairs = [(1u16, 2u16, -30i16), (1, 3, 15), (4, 1, 7), (5, 5, 9)];
        for chop in [10usize, 16] {
            let mut tables = base_tables(8, 1, 1000, hmtx_long(&[(600, 0)]), cmap4_simple(&[]));
            tables.push((b"kern", kern0_table(&pairs)));
            let mut bytes = sfnt(0x0001_0000, &tables);
            bytes.truncate(bytes.len() - chop);
            let font = Font::parse(bytes).expect("kern pair payload is lazily read");
            assert_eq!(font.kerning_between_glyphs(1, 2), 0, "chop={chop}");
        }
    }

    // --- glyf / loca edges ----------------------------------------------

    #[test]
    fn glyph_range_rejects_inverted_and_overlong_loca_entries() {
        // loca (short) = [4, 2, 6]: glyph 0 is inverted (end < start); glyph 1
        // claims [2, 6) but the glyf table is only 4 bytes long.
        let mut loca = Vec::new();
        push16(&mut loca, 2);
        push16(&mut loca, 1);
        push16(&mut loca, 3);
        let mut tables = base_tables(
            2,
            2,
            1000,
            hmtx_long(&[(500, 0), (500, 0)]),
            cmap4_simple(&[]),
        );
        tables.push((b"loca", loca));
        tables.push((b"glyf", vec![0u8; 4]));
        let font = parse(&tables);
        assert!(font.has_glyf_outlines());
        assert_eq!(font.glyph_data(0), None);
        assert_eq!(font.glyph_data(1), None);
        assert_eq!(font.glyph_bbox(0), None);
        assert!(!font.is_composite(0));
    }

    #[test]
    fn glyph_components_walk_all_transform_variants() {
        let font = zoo_font();
        assert!(font.glyph_components(0).is_empty()); // empty glyph
        assert!(font.glyph_components(1).is_empty()); // simple glyph
        assert_eq!(font.glyph_components(2), vec![5]); // WE_HAVE_A_SCALE
        assert_eq!(font.glyph_components(3), vec![5]); // X_AND_Y_SCALE
        assert_eq!(font.glyph_components(4), vec![5]); // TWO_BY_TWO
        assert_eq!(font.glyph_components(6), vec![2, 3]); // word args + MORE
        assert_eq!(font.glyph_components(7), vec![5]); // MORE, record ends at glyph end
        assert_eq!(font.glyph_components(10), vec![5]); // junk after the last record
        assert!(font.glyph_components(11).is_empty()); // 2x2 payload overruns glyph
        assert!(font.is_composite(2));
        assert!(!font.is_composite(1));
        assert!(!font.is_composite(0));
        assert_eq!(font.glyph_bbox(2), Some([1, 2, 3, 4]));
        assert_eq!(font.glyph_bbox(0), None);
        assert_eq!(font.glyph_data(0), Some(&[][..]));
    }

    #[test]
    fn glyph_components_stop_at_truncated_component_records() {
        // keep = physically present bytes of the 16-byte composite: 1 cuts the
        // contour count, 10 cuts the first record's flags, 12 its glyph index.
        for keep in [1usize, 10, 12] {
            let font = truncated_composite_font(keep);
            assert!(font.glyph_components(0).is_empty(), "keep={keep}");
            assert_eq!(font.glyph_data(0), None, "keep={keep}");
        }
    }

    // --- subsetting edges -------------------------------------------------

    #[test]
    fn subset_rewrites_component_ids_across_transform_variants() {
        let font = zoo_font();
        let (bytes, remap) = font.subset_glyphs(&[2, 3, 4], &[]).expect("subset");
        let remap: Vec<(u16, u16)> = remap.into_iter().collect();
        assert_eq!(remap, vec![(0, 0), (2, 1), (3, 2), (4, 3), (5, 4)]);
        let sub = Font::parse(bytes).expect("subset re-parses");
        assert_eq!(sub.num_glyphs, 5);
        assert_eq!(sub.glyph_components(1), vec![4]);
        assert_eq!(sub.glyph_components(2), vec![4]);
        assert_eq!(sub.glyph_components(3), vec![4]);
        assert_eq!(sub.glyph_bbox(1), Some([1, 2, 3, 4]));
        assert_eq!(sub.advance_width(1), 502);
        assert_eq!(sub.left_side_bearing(1), 2);
        assert_eq!(sub.advance_width(4), 505);
        assert_eq!(sub.left_side_bearing(4), 5);
    }

    #[test]
    fn subset_closure_skips_component_ids_past_num_glyphs() {
        let font = zoo_font();
        let (bytes, remap) = font.subset_glyphs(&[9], &[]).expect("subset");
        assert_eq!(remap.get(&9).copied(), Some(1));
        assert_eq!(remap.len(), 2); // .notdef + composite; gid 900 never joins
        let sub = Font::parse(bytes).expect("subset re-parses");
        assert_eq!(sub.num_glyphs, 2);
        // The out-of-range component was substituted with .notdef.
        assert_eq!(sub.glyph_components(1), vec![0]);
    }

    #[test]
    fn subset_shares_a_component_between_two_composites() {
        let font = zoo_font();
        let (bytes, remap) = font.subset_glyphs(&[2, 4], &[]).expect("subset");
        let remap: Vec<(u16, u16)> = remap.into_iter().collect();
        assert_eq!(remap, vec![(0, 0), (2, 1), (4, 2), (5, 3)]);
        let sub = Font::parse(bytes).expect("subset re-parses");
        assert_eq!(sub.glyph_components(1), vec![3]);
        assert_eq!(sub.glyph_components(2), vec![3]);
    }

    #[test]
    fn subset_tolerates_composite_whose_last_record_dangles_more() {
        // `glyph_components` tolerates a final record with MORE_COMPONENTS
        // set and nothing after it (gid 7); `subset_glyph_bytes` now mirrors
        // that policy — the dangling MORE flag is cleared on the final record
        // and the truncated composite is emitted instead of failing the whole
        // font subset.
        let font = zoo_font();
        assert_eq!(font.glyph_components(7), vec![5]);
        let mut new_of = vec![MISSING_GLYPH_REMAP; usize::from(font.num_glyphs)];
        new_of[0] = 0;
        new_of[5] = 1;
        new_of[7] = 2;
        let out = font
            .subset_glyph_bytes(7, &new_of)
            .expect("dangling MORE bit is tolerated and stripped");
        // The MORE bit on gid 7's single component record (offset 10) is gone.
        assert_eq!(be_u16(&out, 10), Some(0));
        assert!(font.subset_glyphs(&[7], &[]).is_some());
    }

    #[test]
    fn subset_tolerates_composite_whose_dangling_record_claims_instructions() {
        // A final record with WE_HAVE_INSTRUCTIONS|MORE_COMPONENTS and zero
        // bytes behind it: the reader stops the walk, so the subsetter must
        // too — dropping both claims rather than failing the whole font on
        // the instruction_len read past the glyph end.
        let glyph = composite_glyph([0; 4], &[(0x0100 | 0x0020, 0, &[0, 0])], &[]);
        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        push16(&mut loca, 0); // glyph 0 starts (and ends: it is empty)
        push16(&mut loca, 0);
        glyf.extend_from_slice(&glyph);
        push16(&mut loca, u16::try_from(glyf.len() / 2).unwrap());
        let mut tables = base_tables(
            2,
            1,
            1000,
            hmtx_long(&[(500, 0), (500, 1)]),
            cmap4_simple(&[]),
        );
        tables.push((b"loca", loca));
        tables.push((b"glyf", glyf));
        let font = parse(&tables);

        let mut new_of = vec![MISSING_GLYPH_REMAP; usize::from(font.num_glyphs)];
        new_of[0] = 0;
        new_of[1] = 1;
        let out = font
            .subset_glyph_bytes(1, &new_of)
            .expect("dangling INSTRUCTIONS|MORE record is tolerated");
        // Both the MORE and the instruction claim are gone from the final
        // record's flags (offset 10).
        let flags = be_u16(&out, 10).expect("record flags readable");
        assert_eq!(
            flags & (0x0100 | 0x0020),
            0,
            "MORE and INSTRUCTIONS cleared"
        );
    }

    /// Empty outlines make large cmap fixtures cheap without weakening glyph
    /// validation: every glyph has a valid, equal pair of loca offsets.
    fn bmp_subset_fixture(num_glyphs: u16, groups: &[(u32, u32, u32)]) -> Font {
        let metrics: Vec<_> = (0..num_glyphs).map(|gid| (500 + gid, 0)).collect();
        let mut cmap = cmap12_table(groups);
        cmap[4..6].copy_from_slice(&0u16.to_be_bytes());
        cmap[6..8].copy_from_slice(&4u16.to_be_bytes());
        let mut tables = base_tables(num_glyphs, num_glyphs, 1000, hmtx_long(&metrics), cmap);
        tables.push((b"loca", vec![0; (usize::from(num_glyphs) + 1) * 2]));
        tables.push((b"glyf", Vec::new()));
        parse(&tables)
    }

    #[test]
    fn small_bmp_subset_preserves_existing_format4_bytes() {
        let font = bmp_subset_fixture(6, &[(0x41, 0x42, 4)]);
        let subset = font.try_subset(&['A', 'B']).expect("small subset");
        let (offset, len) = find_table_full(&subset.bytes, b"cmap").expect("cmap");
        // The adjacent A/B mappings deliberately remain separate segments.
        let expected_words: [u16; 26] = [
            0, 1, 3, 1, 0, 12, 4, 40, 0, 6, 4, 1, 2, 0x41, 0x42, 0xffff, 0, 0x41, 0x42, 0xffff,
            0xffc0, 0xffc0, 1, 0, 0, 0,
        ];
        let expected: Vec<_> = expected_words
            .into_iter()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(&subset.bytes[offset..offset + len], expected);
    }

    #[test]
    fn large_bmp_subset_compacts_format4_and_preserves_sparse_aliases() {
        const COUNT: u32 = 8_190;
        let font = bmp_subset_fixture(
            u16::try_from(COUNT + 4).unwrap(),
            &[
                (0x3400, 0x3400 + COUNT - 1, 4),
                (0x6000, 0x6000, 10),
                (0x7000, 0x7000, 2),
            ],
        );
        let mut keep: Vec<_> = (0x3400..0x3400 + COUNT)
            .filter_map(char::from_u32)
            .collect();
        keep.extend(['\u{6000}', '\u{7000}']);
        let subset = font.try_subset(&keep).expect("large BMP subset");
        let (offset, len) = find_table_full(&subset.bytes, b"cmap").expect("cmap");
        assert_eq!(be_u16(&subset.bytes, offset + 4), Some(3));
        assert_eq!(be_u16(&subset.bytes, offset + 6), Some(1));
        assert_eq!(be_u16(&subset.bytes, offset + 12), Some(4));
        assert_eq!(len, 60, "three mapping segments plus sentinel");
        assert_eq!(subset.glyph_map[4], 2, "unused original glyphs are removed");
        let reparsed = Font::parse(subset.bytes.clone()).expect("reparse compact cmap");
        for &ch in &keep {
            let original = font.glyph_index(ch);
            let remapped = reparsed.glyph_index(ch);
            assert_ne!(remapped, 0, "lost {ch:?}");
            assert_eq!(remapped, subset.glyph_map[usize::from(original)]);
            assert_eq!(
                reparsed.advance_width(remapped),
                font.advance_width(original)
            );
        }
        assert_eq!(
            reparsed.glyph_index('\u{6000}'),
            reparsed.glyph_index('\u{3406}')
        );
        assert_eq!(reparsed.glyph_index('\u{6001}'), 0);
        keep.reverse();
        keep.push('\u{6000}');
        assert_eq!(font.subset(&keep).expect("legacy API"), subset.bytes);
    }

    #[test]
    fn large_sparse_bmp_subset_uses_unicode_format12_when_segments_cannot_fit() {
        // Alternating aliases at nonadjacent codepoints cannot coalesce into
        // format-4 segments, even though only two actual glyphs are retained.
        let groups: Vec<_> = (0..8_190u32)
            .map(|i| {
                (
                    0x3400 + i * 2,
                    0x3400 + i * 2,
                    if i % 2 == 0 { 4 } else { 8 },
                )
            })
            .collect();
        let font = bmp_subset_fixture(9, &groups);
        let keep: Vec<_> = groups
            .iter()
            .filter_map(|&(cp, _, _)| char::from_u32(cp))
            .collect();
        let subset = font.try_subset(&keep).expect("large sparse BMP subset");
        let (offset, _) = find_table_full(&subset.bytes, b"cmap").expect("cmap");
        assert_eq!(be_u16(&subset.bytes, offset + 4), Some(0));
        assert_eq!(be_u16(&subset.bytes, offset + 6), Some(4));
        assert_eq!(be_u16(&subset.bytes, offset + 12), Some(12));
        let reparsed = Font::parse(subset.bytes.clone()).expect("reparse Unicode cmap");
        for &ch in &keep {
            let original = font.glyph_index(ch);
            let remapped = reparsed.glyph_index(ch);
            assert_eq!(remapped, subset.glyph_map[usize::from(original)]);
            assert_ne!(remapped, 0);
            assert_eq!(
                reparsed.advance_width(remapped),
                font.advance_width(original)
            );
        }
        assert_eq!(
            reparsed.glyph_index('\u{3401}'),
            0,
            "sparse gaps stay unmapped"
        );
        assert_eq!(font.subset(&keep).expect("legacy API"), subset.bytes);
    }

    #[test]
    fn subset_emits_format12_cmap_when_supplementary_plane_is_kept() {
        // A source cmap whose full-Unicode subtable maps both BMP letters and
        // script letters: the subset must carry every kept char across the
        // plane boundary, renumbering gids while keeping the format-12 table.
        let groups: &[(u32, u32, u32)] =
            &[(u32::from('A'), u32::from('B'), 1), (0x1D49C, 0x1D49D, 3)];
        let mut tables = base_tables(
            5,
            1,
            1000,
            hmtx_long(&[(500, 0), (505, 1), (510, 2), (515, 3)]),
            cmap12_table(groups),
        );

        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        push16(&mut loca, 0);
        for _ in 0..4 {
            let g = simple_glyph16();
            glyf.extend_from_slice(&g);
            push16(&mut loca, u16::try_from(glyf.len() / 2).unwrap());
        }
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
        tables.push((b"loca", loca));
        tables.push((b"glyf", glyf));
        let font = parse(&tables);
        assert_ne!(font.glyph_index('A'), 0);
        assert_ne!(font.glyph_index('\u{1D49C}'), 0);

        let subset = font
            .subset(&['A', 'B', '\u{1D49C}', '\u{1D49D}'])
            .expect("subset");
        let reparsed = Font::parse(subset).expect("subset re-parses");
        assert_ne!(reparsed.glyph_index('A'), 0, "BMP letter survives");
        assert_ne!(reparsed.glyph_index('B'), 0, "BMP letter survives");
        assert_ne!(
            reparsed.glyph_index('\u{1D49C}'),
            0,
            "script A must survive the subset"
        );
        assert_ne!(
            reparsed.glyph_index('\u{1D49D}'),
            0,
            "script B must survive the subset"
        );
    }

    #[test]
    fn subset_strips_valid_composite_instructions_and_clears_the_flag() {
        let font = zoo_font();
        let mut new_of = vec![MISSING_GLYPH_REMAP; usize::from(font.num_glyphs)];
        new_of[0] = 0;
        new_of[5] = 1;
        new_of[12] = 2;
        let out = font
            .subset_glyph_bytes(12, &new_of)
            .expect("valid instructions strip");
        assert_eq!(out.len(), 16); // 20 minus the length field and 2 bytes
        assert_eq!(be_u16(&out, 10), Some(0)); // WE_HAVE_INSTRUCTIONS cleared
        assert_eq!(be_u16(&out, 12), Some(1)); // component 5 renumbered
        let (bytes, remap) = font.subset_glyphs(&[12], &[]).expect("subset");
        assert_eq!(remap.get(&12).copied(), Some(2));
        let sub = Font::parse(bytes).expect("subset re-parses");
        assert_eq!(sub.glyph_components(2), vec![1]);
    }

    #[test]
    fn subset_cmap_skips_supplementary_plane_chars() {
        let font = zoo_font();
        let (bytes, _) = font.subset_glyphs(&[2], &['😀']).expect("subset");
        let sub = Font::parse(bytes).expect("subset re-parses");
        assert_eq!(sub.glyph_index('😀'), 0); // never entered the format-4 cmap
    }

    #[test]
    fn subset_rejects_composite_with_overlong_instruction_claim() {
        let font = zoo_font();
        let mut new_of = vec![MISSING_GLYPH_REMAP; usize::from(font.num_glyphs)];
        new_of[0] = 0;
        new_of[5] = 1;
        new_of[8] = 2;
        assert_eq!(font.subset_glyph_bytes(8, &new_of), None);
        assert!(font.subset_glyphs(&[8], &[]).is_none());
    }

    #[test]
    fn strip_simple_glyph_instructions_rejects_overlong_length() {
        let mut glyph = Vec::new();
        push_i16(&mut glyph, 1);
        glyph.extend_from_slice(&[0u8; 8]); // bbox
        push16(&mut glyph, 0); // endPtsOfContours[0]
        push16(&mut glyph, 255); // instructionLength reaching past the data
        assert_eq!(strip_simple_glyph_instructions(&glyph, 1), None);
    }

    // --- cmap lookup paths --------------------------------------------------

    #[test]
    fn cmap4_truncated_segment_arrays_fall_back_to_uncached_lookup() {
        // Six declared segments; idRangeOffset[5] is cut off by the file end,
        // so the parse-time cache fails and lookups walk the raw arrays.
        // idRangeOffsets of segments 1/2 alias later idRangeOffset entries as
        // their glyphIdArray storage.
        let segs = [
            (0x5Au16, 0x41u16, 1u16.wrapping_sub(0x41), 0u16), // 'A'..'Z' -> 1..26
            (0x61, 0x61, 1, 6),                                // 'a' -> array at iro[4]
            (0x62, 0x62, 0, 2),                                // 'b' -> array at iro[3] (0)
            (0x63, 0x63, 0, 0),                                // 'c' -> delta path
            (0x64, 0x64, 0, 7),                                // 'd' -> array past EOF
            (0x00FF, 0x00F0, 0, 0),                            // its iro entry is cut off
        ];
        let tables = base_tables(30, 1, 1000, hmtx_long(&[(500, 0)]), cmap4_table(&segs, &[]));
        let mut bytes = sfnt(0x0001_0000, &tables);
        bytes.truncate(bytes.len() - 2); // drop idRangeOffset[5]
        let font = Font::parse(bytes).expect("cmap payload is lazily read");
        assert!(font.cmap4_cache.is_none());
        assert_eq!(font.glyph_index('A'), 1);
        assert_eq!(font.glyph_index('Z'), 26);
        assert_eq!(font.glyph_index('@'), 0); // below the first segment start
        assert_eq!(font.glyph_index('a'), 8); // glyphIdArray 7 + idDelta 1
        assert_eq!(font.glyph_index('b'), 0); // glyphIdArray slot holds 0
        assert_eq!(font.glyph_index('c'), 99); // idDelta 0 -> the code itself
        assert_eq!(font.glyph_index('d'), 0); // glyphIdArray slot beyond EOF
        assert_eq!(font.glyph_index('õ'), 0); // idRangeOffset entry beyond EOF
        assert_eq!(font.glyph_index('Ā'), 0); // above every segment
        assert_eq!(font.glyph_index('😀'), 0); // beyond the BMP
    }

    #[test]
    fn cmap4_cached_lookup_reads_glyph_id_array() {
        let segs = [(0x42u16, 0x41u16, 3u16, 4u16), (0xFFFF, 0xFFFF, 1, 0)];
        let mut array = Vec::new();
        push16(&mut array, 7);
        push16(&mut array, 0);
        let font = parse(&base_tables(
            20,
            1,
            1000,
            hmtx_long(&[(500, 0)]),
            cmap4_table(&segs, &array),
        ));
        let cache = font.cmap4_cache.as_ref().expect("valid table caches");
        assert!(cache.sorted_by_end);
        assert_eq!(font.glyph_index('A'), 10); // glyphIdArray 7 + idDelta 3
        assert_eq!(font.glyph_index('B'), 0); // glyphIdArray slot holds 0
        assert_eq!(font.glyph_index('C'), 0); // below the final segment's start
    }

    #[test]
    fn cmap4_unsorted_segments_use_first_match_linear_scan() {
        let segs = [
            (0x61u16, 0x61u16, 2u16.wrapping_sub(0x61), 0u16),
            (0x5A, 0x41, 1u16.wrapping_sub(0x41), 0),
            (0xFFFF, 0xFFFF, 1, 0),
        ];
        let font = parse(&base_tables(
            30,
            1,
            1000,
            hmtx_long(&[(500, 0)]),
            cmap4_table(&segs, &[]),
        ));
        let cache = font
            .cmap4_cache
            .as_ref()
            .expect("caches even when unsorted");
        assert!(!cache.sorted_by_end);
        assert_eq!(font.glyph_index('a'), 2);
        // The linear scan takes the FIRST segment whose end covers the code,
        // so the out-of-order table shadows 'A' behind the 'a' segment.
        assert_eq!(font.glyph_index('A'), 0);
        assert_eq!(font.glyph_index('p'), 0);
    }

    #[test]
    fn cmap4_unsorted_lookup_misses_when_no_segment_covers_the_code() {
        // Malformed table: no final 0xFFFF segment AND out-of-order ends, so
        // the cached linear scan can run off the end of the segment list.
        let segs = [
            (0x61u16, 0x61u16, 2u16.wrapping_sub(0x61), 0u16),
            (0x5A, 0x41, 1u16.wrapping_sub(0x41), 0),
        ];
        let font = parse(&base_tables(
            30,
            1,
            1000,
            hmtx_long(&[(500, 0)]),
            cmap4_table(&segs, &[]),
        ));
        assert!(!font.cmap4_cache.as_ref().expect("caches").sorted_by_end);
        assert_eq!(font.glyph_index('a'), 2);
        assert_eq!(font.glyph_index('p'), 0); // beyond every segment end
    }

    #[test]
    fn select_cmap_accepts_format4_under_a_non_bmp_encoding_record() {
        // A (3,10) record pointing at a format-4 subtable ranks lowest but is
        // still selected when nothing better exists.
        let mut cmap = cmap4_simple(&[(0x41, 1)]);
        cmap[6..8].copy_from_slice(&10u16.to_be_bytes()); // encodingID 1 -> 10
        let font = parse(&base_tables(5, 1, 1000, hmtx_long(&[(500, 0)]), cmap));
        assert_eq!(font.cmap_format, 4);
        assert_eq!(font.glyph_index('A'), 1);
    }

    #[test]
    fn cmap12_groups_map_across_planes_and_truncate_gids() {
        let cmap = cmap12_table(&[
            (0x41, 0x5A, 100),
            (0x2000, 0x2000, 0x0001_2345),
            (0x1F600, 0x1F601, 7),
        ]);
        let font = parse(&base_tables(200, 1, 1000, hmtx_long(&[(500, 0)]), cmap));
        assert_eq!(font.cmap_format, 12);
        assert!(font.cmap4_cache.is_none());
        assert_eq!(font.glyph_index('A'), 100);
        assert_eq!(font.glyph_index('Z'), 125);
        assert_eq!(font.glyph_index('\u{2000}'), 0x2345); // gid wraps to u16
        assert_eq!(font.glyph_index('😀'), 7);
        assert_eq!(font.glyph_index('😁'), 8);
        assert_eq!(font.glyph_index('0'), 0); // in no group
    }

    #[test]
    fn cmap12_disjoint_groups_match_every_boundary_alias_and_hole() {
        // Supplementary, noncontiguous ranges with deliberately repeated
        // glyph IDs. Validate the mapping independently of group traversal.
        let groups: Vec<_> = (0..4096)
            .map(|i| (0x10000 + i * 7, 0x10003 + i * 7, 1 + i % 3))
            .collect();
        let font = bmp_subset_fixture(8, &groups);
        assert!(font.cmap12_index.as_ref().unwrap().ordered);
        for i in 0..4096 * 7 {
            let cp = char::from_u32(0x10000 + i).unwrap();
            let expected = if i % 7 < 4 {
                1 + (i / 7) % 3 + i % 7
            } else {
                0
            };
            assert_eq!(u32::from(font.glyph_index(cp)), expected, "{cp:?}");
        }
        assert_eq!(font.glyph_index(char::MAX), 0);
        assert_eq!(font.glyph_index('A'), 0);
    }

    #[test]
    fn cmap12_unordered_or_overlapping_groups_never_use_binary_search() {
        for groups in [
            [(0x41, 0x43, 1), (0x43, 0x47, 7), (0x200, 0x201, 5)],
            [(0x200, 0x201, 5), (0x41, 0x43, 1), (0x43, 0x47, 7)],
            [(0x41, 0x43, 1), (0x47, 0x44, 7), (0x200, 0x201, 5)],
        ] {
            let font = bmp_subset_fixture(12, &groups);
            assert!(!font.cmap12_index.as_ref().unwrap().ordered);
            // The first group wins at a shared endpoint, even during
            // Latin-1 cache population. Later disjoint groups still work.
            assert_eq!(font.glyph_index('C'), 3);
            assert_eq!(font.glyph_index('\u{201}'), 6);
        }
    }

    #[test]
    fn cmap12_never_reads_groups_past_subtable_parent_or_physical_end() {
        let mut cmap = cmap12_table(&[(0x41, 0x42, 1), (0x200, 0x201, 5)]);
        cmap[24..28].copy_from_slice(&u32::MAX.to_be_bytes());
        let bytes = sfnt(
            0x0001_0000,
            &base_tables(8, 1, 1000, hmtx_long(&[(500, 0)]), cmap),
        );
        let (start, len) = find_table_full(&bytes, b"cmap").unwrap();
        let mut short_subtable = bytes.clone();
        write_u32(&mut short_subtable, start + 16, 28).unwrap();
        let mut short_parent = bytes.clone();
        // cmap is the final sfnt record in base_tables.
        write_u32(&mut short_parent, 12 + 4 * 16 + 12, (len - 1) as u32).unwrap();
        let mut truncated = bytes;
        truncated.truncate(start + len - 1);
        for data in [short_subtable, short_parent, truncated] {
            let font = Font::parse(data).unwrap();
            assert_eq!(font.glyph_index('B'), 2);
            assert_eq!(font.glyph_index('\u{200}'), 0);
        }
    }

    // --- GPOS -----------------------------------------------------------

    #[test]
    fn gpos_extension_lookup_resolves_wrapped_pair_kerning() {
        let kern = gpos_font(1, 2, 0, 1);
        assert_eq!(kern.pair(5, 6), -40);
        assert_eq!(kern.pair(5, 7), 0);
        assert_eq!(kern.pair(6, 6), 0);
    }

    #[test]
    fn gpos_skips_foreign_extensions_bad_formats_and_lookup_indices() {
        // Extension wrapping a non-pair lookup type is ignored.
        assert_eq!(gpos_font(1, 5, 0, 1).pair(5, 6), 0);
        // Extension subtable with an unknown format fails to resolve.
        assert_eq!(gpos_font(2, 2, 0, 1).pair(5, 6), 0);
        // Wrapped pair subtable with an unknown posFormat parses to nothing.
        assert_eq!(gpos_font(1, 2, 0, 3).pair(5, 6), 0);
        // A kern feature pointing past the lookup list is skipped.
        assert_eq!(gpos_font(1, 2, 9, 1).pair(5, 6), 0);
    }

    #[test]
    fn gpos_truncated_structures_yield_empty_kerning() {
        // Each end point cuts the table just before a field the walker needs:
        // 16 the feature offset, 20 the lookup-index count, 22 the index slot,
        // 26 the lookup offset slot, 28 the lookup type, 32 the subtable
        // count, 34 the subtable offset slot.
        for end in [16usize, 20, 22, 26, 28, 32, 34] {
            let mut g = gpos_table(1, 2, 0, 1);
            g.truncate(end);
            assert_eq!(gpos_kerning_of(g).pair(5, 6), 0, "end={end}");
        }
        // featureCount over-claim: trailing phantom records read garbage tags
        // until the walk falls off the table; the real record still applies.
        let mut over = gpos_table(1, 2, 0, 1);
        over[10..12].copy_from_slice(&12u16.to_be_bytes());
        assert_eq!(gpos_kerning_of(over).pair(5, 6), -40);
        // A direct non-pair, non-extension lookup type is ignored.
        let mut direct = gpos_table(1, 2, 0, 1);
        direct[28..30].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(gpos_kerning_of(direct).pair(5, 6), 0);
    }

    #[test]
    fn resolve_extension_requires_format_1() {
        let mut d = Vec::new();
        push16(&mut d, 2);
        push16(&mut d, 2);
        push32(&mut d, 8);
        assert_eq!(resolve_extension(&d, 0), None);
        d[0..2].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(resolve_extension(&d, 0), Some((2, 8)));
        // Unknown pair-subtable formats are rejected outright.
        assert!(parse_pair_subtable(&[0, 3], 0).is_none());
    }

    #[test]
    fn value_record_x_advance_field_extraction() {
        // No X_ADVANCE bit: defined as zero without touching the data.
        assert_eq!(value_record_x_advance(&[], 0, 0), Some(0));
        // X/Y placement precede xAdvance: skip 4 bytes.
        let rec = [0, 0, 0, 0, 0x12, 0x34];
        assert_eq!(value_record_x_advance(&rec, 0, 0x0007), Some(0x1234));
        // Truncated record with the bit set: undecodable.
        assert_eq!(value_record_x_advance(&[0], 0, 0x0004), None);
    }

    #[test]
    fn coverage_and_class_def_malformed_and_boundary_variants() {
        // Coverage format-2 range with end < start contributes nothing.
        let mut cov = Vec::new();
        push16(&mut cov, 2);
        push16(&mut cov, 1);
        push16(&mut cov, 20); // start
        push16(&mut cov, 10); // end < start
        push16(&mut cov, 0);
        assert_eq!(parse_coverage_glyphs(&cov, 0), Some(Vec::new()));
        // Coverage format 3 does not exist.
        assert_eq!(parse_coverage_glyphs(&[0, 3, 0, 0], 0), None);
        // ClassDef format 3 does not exist.
        assert!(parse_class_def(&[0, 3, 0, 0], 0).is_none());

        // Format-1 class array: in-range indices map, everything else class 0.
        let mut cd = Vec::new();
        push16(&mut cd, 1);
        push16(&mut cd, 5); // startGlyphID
        push16(&mut cd, 2); // glyphCount
        push16(&mut cd, 7);
        push16(&mut cd, 9);
        let cd1 = parse_class_def(&cd, 0).expect("format 1 parses");
        assert_eq!(cd1.class(5), 7);
        assert_eq!(cd1.class(6), 9);
        assert_eq!(cd1.class(7), 0); // past the array
        assert_eq!(cd1.class(4), 0); // before startGlyphID

        // Format-2 ranges: covered ranges map, gaps are class 0.
        let mut cd2b = Vec::new();
        push16(&mut cd2b, 2);
        push16(&mut cd2b, 1);
        push16(&mut cd2b, 10);
        push16(&mut cd2b, 20);
        push16(&mut cd2b, 3);
        let cd2 = parse_class_def(&cd2b, 0).expect("format 2 parses");
        assert_eq!(cd2.class(15), 3);
        assert_eq!(cd2.class(9), 0);
        assert_eq!(cd2.class(21), 0);
    }

    #[test]
    fn kern_subtable_format2_guards_class_ranges_and_empty_matrix() {
        let st = KernSubtable::Format2 {
            coverage: vec![5, 9],
            class1: ClassDef::Format1 {
                start: 5,
                classes: vec![1, 0, 0, 0, 9],
            },
            class2: ClassDef::Format1 {
                start: 6,
                classes: vec![1, 7],
            },
            class1_count: 2,
            class2_count: 2,
            matrix: vec![0, 0, 0, -55],
        };
        assert_eq!(st.lookup(4, 6), None); // left glyph not covered
        assert_eq!(st.lookup(5, 6), Some(-55)); // classes (1, 1) -> cell 3
        assert_eq!(st.lookup(9, 6), Some(0)); // class1 out of declared range
        assert_eq!(st.lookup(5, 7), Some(0)); // class2 out of declared range

        let empty = KernSubtable::Format2 {
            coverage: vec![5],
            class1: ClassDef::Format2 {
                ranges: Vec::new(),
                dense: true,
            },
            class2: ClassDef::Format2 {
                ranges: Vec::new(),
                dense: true,
            },
            class1_count: 1,
            class2_count: 1,
            matrix: Vec::new(),
        };
        assert_eq!(empty.lookup(5, 6), Some(0));

        // A covered-but-zero first subtable still wins over later subtables.
        let kerning = Kerning::from_subtables(vec![empty, st]);
        assert_eq!(kerning.pair(5, 6), 0);
        assert_eq!(kerning.pair(4, 6), 0);
    }

    #[test]
    fn for_each_ascii_pair_matches_brute_force_pair_on_bundled_faces() {
        // Every bundled face that ships GPOS kerning — IBM Plex Sans carries
        // the richest tables — must produce, via enumeration, exactly the
        // matrix that probing all 16,384 ASCII byte pairs through `pair`
        // produces. Also checks the "nonzero cells only" emission contract.
        let base = env!("CARGO_MANIFEST_DIR");
        let mut any_kerning_face = false;
        for path in [
            "/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-Bold.ttf",
            "/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf",
            "/fonts/computer-modern/cmunrm.ttf",
            "/fonts/computer-modern/cmuntt.ttf",
            "/fonts/noto-sans-math/NotoSansMathSymbols.ttf",
        ] {
            let Ok(bytes) = std::fs::read(format!("{base}{path}")) else {
                continue;
            };
            let Ok(font) = Font::parse(bytes) else {
                continue;
            };
            let kern = font.gpos_kerning();
            let glyphs: [u16; 128] = std::array::from_fn(|b| font.glyph_index(b as u8 as char));
            let nonzero_pairs = kern
                .subtables
                .iter()
                .map(|st| match st {
                    KernSubtable::Format1 { pairs } => pairs.len(),
                    KernSubtable::Format2 { coverage, .. } => coverage.len() * 128,
                })
                .sum::<usize>();
            if nonzero_pairs == 0 {
                continue;
            }
            any_kerning_face = true;

            let mut enumerated = [0i16; 128 * 128];
            let mut emitted = 0usize;
            kern.for_each_ascii_pair(
                |b| glyphs[usize::from(b)],
                |l, r, v| {
                    enumerated[usize::from(l) * 128 + usize::from(r)] = v;
                    emitted += 1;
                },
            );

            let mut brute = [0i16; 128 * 128];
            for l in 0..128usize {
                for r in 0..128usize {
                    brute[l * 128 + r] = kern.pair(glyphs[l], glyphs[r]);
                }
            }
            assert_eq!(enumerated, brute, "enumeration != brute force for {path}");
            assert_eq!(
                emitted,
                brute.iter().filter(|&&v| v != 0).count(),
                "emission count != nonzero cells for {path}"
            );
        }
        assert!(
            any_kerning_face,
            "test is vacuous: no bundled face has GPOS kerning"
        );
    }

    #[test]
    fn for_each_ascii_pair_first_match_duplicate_glyphs_and_zero_shadowing() {
        // glyph_of: bytes 10..=12 -> gids 5..=7, bytes 13 and 14 both -> gid 9
        // (duplicate mapping), everything else -> its own gid.
        let glyph_of = |b: u8| -> u16 {
            match b {
                10..=12 => u16::from(b) - 5,
                13 | 14 => 9,
                other => u16::from(other),
            }
        };

        let covered_all_rights = KernSubtable::Format2 {
            coverage: vec![5],
            class1: ClassDef::Format1 {
                start: 5,
                classes: vec![1],
            },
            class2: ClassDef::Format1 {
                start: 6,
                classes: vec![1, 1],
            },
            class1_count: 2,
            class2_count: 2,
            // (c1=1, c2=1) -> -25 for rights of class 1 (gids 6, 7);
            // (c1=1, c2=0) -> 30 for rights of class 0 (incl. gid 9).
            matrix: vec![0, 0, 30, -25],
        };
        let specific = KernSubtable::Format1 {
            pairs: PairMap::from_iter([(pair_key(5, 6), -99), (pair_key(9, 9), -12)]),
        };
        let out_of_range_class_zero = KernSubtable::Format2 {
            coverage: vec![9],
            class1: ClassDef::Format1 {
                start: 9,
                classes: vec![9], // class 9 >= class1_count 2 -> defined 0
            },
            class2: ClassDef::Format2 {
                ranges: Vec::new(),
                dense: true,
            },
            class1_count: 2,
            class2_count: 2,
            matrix: vec![0; 4],
        };
        let defined_zero = KernSubtable::Format1 {
            pairs: PairMap::from_iter([(pair_key(6, 6), 0)]),
        };
        let shadowed = KernSubtable::Format1 {
            pairs: PairMap::from_iter([(pair_key(6, 6), -77)]),
        };

        let kerning = Kerning::from_subtables(vec![
            covered_all_rights,
            specific,
            out_of_range_class_zero,
            defined_zero,
            shadowed,
        ]);

        let mut enumerated = [0i16; 128 * 128];
        kerning.for_each_ascii_pair(glyph_of, |l, r, v| {
            enumerated[usize::from(l) * 128 + usize::from(r)] = v;
        });
        let mut brute = [0i16; 128 * 128];
        for l in 0..128usize {
            for r in 0..128usize {
                brute[l * 128 + r] = kerning.pair(glyph_of(l as u8), glyph_of(r as u8));
            }
        }
        assert_eq!(enumerated, brute);

        // Spot-check the first-match story: the format-2 subtable wins over
        // the format-1 (5,6) pair; both duplicate bytes carry (9,9); the
        // defined zero on (6,6) shadows the later -77; rights outside every
        // class stay 0.
        let cell = |l: u8, r: u8| enumerated[usize::from(l) * 128 + usize::from(r)];
        assert_eq!(cell(10, 11), -25); // gids (5,6): format 2 beats -99
        assert_eq!(cell(10, 12), -25); // gids (5,7)
        assert_eq!(cell(10, 13), 30); // gids (5,9): class-0 right
        assert_eq!(cell(13, 13), -12); // gids (9,9): format 1 beats the zero
        assert_eq!(cell(13, 14), -12);
        assert_eq!(cell(14, 13), -12);
        assert_eq!(cell(14, 14), -12);
        assert_eq!(cell(11, 11), 0); // gids (6,6): defined 0 shadows -77
        assert_eq!(cell(13, 11), 0); // gids (9,6): out-of-range class -> 0

        // An empty kerning enumerates nothing.
        let mut calls = 0;
        Kerning::default().for_each_ascii_pair(glyph_of, |_, _, _| calls += 1);
        assert_eq!(calls, 0);
    }

    #[test]
    fn pair_format1_skips_malformed_sets_and_truncated_records() {
        // pairSetCount 2 but the coverage names one glyph; the second set is
        // skipped while the first still yields (5, 6) -> -40.
        let mut d = Vec::new();
        push16(&mut d, 1); // posFormat
        push16(&mut d, 20); // coverage @20
        push16(&mut d, 0x0004); // valueFormat1
        push16(&mut d, 0); // valueFormat2
        push16(&mut d, 2); // pairSetCount
        push16(&mut d, 14); // pairSet[0] @14
        push16(&mut d, 14); // pairSet[1] (no coverage glyph -> skipped)
        push16(&mut d, 1); // pairValueCount
        push16(&mut d, 6); // secondGlyph
        push_i16(&mut d, -40);
        push16(&mut d, 1); // coverage format
        push16(&mut d, 1);
        push16(&mut d, 5);
        let st = parse_pair_subtable(&d, 0).expect("format 1 parses");
        assert_eq!(st.lookup(5, 6), Some(-40));
        assert_eq!(st.lookup(5, 7), None);

        // A pair-set offset pointing past the data contributes nothing.
        let mut d2 = Vec::new();
        push16(&mut d2, 1);
        push16(&mut d2, 12); // coverage @12
        push16(&mut d2, 0x0004);
        push16(&mut d2, 0);
        push16(&mut d2, 1);
        push16(&mut d2, 0x4000); // pairSet[0]: far past the end
        push16(&mut d2, 1);
        push16(&mut d2, 1);
        push16(&mut d2, 5);
        let st2 = parse_pair_subtable(&d2, 0).expect("parses to an empty set");
        assert_eq!(st2.lookup(5, 6), None);

        // pairValueCount claims 2 records but the data ends after the first.
        let mut d3 = Vec::new();
        push16(&mut d3, 1);
        push16(&mut d3, 12); // coverage @12
        push16(&mut d3, 0x0004);
        push16(&mut d3, 0);
        push16(&mut d3, 1);
        push16(&mut d3, 18); // pairSet @18
        push16(&mut d3, 1); // coverage format
        push16(&mut d3, 1);
        push16(&mut d3, 5);
        push16(&mut d3, 2); // pairValueCount (overlong)
        push16(&mut d3, 6);
        push_i16(&mut d3, -40);
        let st3 = parse_pair_subtable(&d3, 0).expect("parses the readable record");
        assert_eq!(st3.lookup(5, 6), Some(-40));
        assert_eq!(st3.lookup(5, 0), None);
    }

    #[test]
    fn pair_format1_work_cap_stops_aliased_pair_set_expansion() {
        // Two pair sets alias one huge set. With 65 535 records the ceiling
        // trips between the sets; with 65 534 it trips inside the second one.
        for count in [65_535u16, 65_534] {
            let mut d = Vec::new();
            push16(&mut d, 1); // posFormat
            push16(&mut d, 14); // coverage @14
            push16(&mut d, 0); // valueFormat1: empty records
            push16(&mut d, 0); // valueFormat2
            push16(&mut d, 2); // pairSetCount
            push16(&mut d, 22); // pairSet[0] @22
            push16(&mut d, 22); // pairSet[1]: aliases the same set
            push16(&mut d, 1); // coverage format
            push16(&mut d, 2);
            push16(&mut d, 5);
            push16(&mut d, 6);
            push16(&mut d, count); // pairValueCount
            d.resize(d.len() + usize::from(count) * 2, 0); // secondGlyph = 0 each
            let st = parse_pair_subtable(&d, 0).expect("parses under the work cap");
            // The first set registers (5, 0); the ceiling stops the aliased
            // second set before it can register (6, 0).
            assert_eq!(st.lookup(5, 0), Some(0), "count={count}");
            assert_eq!(st.lookup(6, 0), None, "count={count}");
        }
    }

    #[test]
    fn pair_format2_empty_value_formats_and_oversized_matrix() {
        // Both value formats empty: the matrix is elided and every covered
        // pair resolves to zero.
        let mut d = Vec::new();
        push16(&mut d, 2); // posFormat
        push16(&mut d, 16); // coverage @16
        push16(&mut d, 0); // valueFormat1
        push16(&mut d, 0); // valueFormat2
        push16(&mut d, 22); // classDef1 @22
        push16(&mut d, 22); // classDef2 @22 (shared)
        push16(&mut d, 1); // class1Count
        push16(&mut d, 1); // class2Count
        push16(&mut d, 1); // coverage format
        push16(&mut d, 1);
        push16(&mut d, 3);
        push16(&mut d, 1); // classdef format 1, empty array
        push16(&mut d, 0);
        push16(&mut d, 0);
        let st = parse_pair_subtable(&d, 0).expect("empty-value format 2 parses");
        assert!(matches!(
            &st,
            KernSubtable::Format2 { matrix, .. } if matrix.is_empty()
        ));
        assert_eq!(st.lookup(3, 42), Some(0));
        assert_eq!(st.lookup(4, 42), None);

        // A declared matrix larger than the whole table is rejected.
        let mut big = Vec::new();
        push16(&mut big, 2);
        push16(&mut big, 16);
        push16(&mut big, 0x0004);
        push16(&mut big, 0);
        push16(&mut big, 22);
        push16(&mut big, 22);
        push16(&mut big, 0xFFFF);
        push16(&mut big, 0xFFFF);
        assert!(parse_pair_subtable(&big, 0).is_none());
    }

    /// Two lookup IDs, repeated extension slots and a direct PairPos alias.
    /// Setting `same_lookup` makes the second ID alias the first lookup too.
    fn aliased_gpos_table(same_lookup: bool) -> Vec<u8> {
        let mut g = Vec::new();
        push32(&mut g, 0x0001_0000);
        push16(&mut g, 0);
        push16(&mut g, 10); // feature list
        push16(&mut g, 26); // lookup list
        push16(&mut g, 1);
        g.extend_from_slice(b"kern");
        push16(&mut g, 8);
        push16(&mut g, 0);
        push16(&mut g, 2); // selected lookup IDs
        push16(&mut g, 0);
        push16(&mut g, 1);
        push16(&mut g, 2); // lookup count
        push16(&mut g, 6); // lookup 0 @32
        push16(&mut g, if same_lookup { 6 } else { 16 });
        push16(&mut g, 9); // extension lookup @32
        push16(&mut g, 0);
        push16(&mut g, 2);
        push16(&mut g, 18); // extension @50
        push16(&mut g, 18); // same extension again
        push16(&mut g, 2); // direct lookup @42
        push16(&mut g, 0);
        push16(&mut g, 1);
        push16(&mut g, 16); // same PairPos @58
        push16(&mut g, 1); // extension format
        push16(&mut g, 2);
        push32(&mut g, 8); // PairPos @58
        assert_eq!(g.len(), 58);
        g.extend_from_slice(&gpos_table(1, 2, 0, 1)[44..]);
        g
    }

    #[test]
    fn gpos_shared_subtables_preserve_distinct_lookup_actions() {
        for same_lookup in [false, true] {
            let kern = gpos_kerning_of(aliased_gpos_table(same_lookup));
            assert_eq!(kern.subtables.len(), 1);
            assert_eq!(kern.lookups.len(), 1);
            assert_eq!(kern.features, [vec![(0, 2)]]);
            // The feature selects indices 0 and 1: two positioning actions,
            // even when those indices alias the same lookup or subtable bytes.
            assert_eq!(kern.pair(5, 6), -80);
            assert_eq!(kern.pair(5, 7), 0);
            assert_gpos_pair_and_ascii(&kern, -80);
        }
    }

    #[test]
    fn gpos_accumulates_lookups_but_preserves_intralookup_precedence() {
        for feature in [vec![0, 1], vec![1, 0], vec![1, 0, 0, 1]] {
            let table = multi_lookup_gpos(&[feature], &[vec![-40, -99], vec![-25]]);
            assert_gpos_pair_and_ascii(&gpos_kerning_of(table), -65);
        }
        let table = multi_lookup_gpos(&[vec![0, 1]], &[vec![0, -99], vec![-25]]);
        assert_gpos_pair_and_ascii(&gpos_kerning_of(table), -25);
    }

    #[test]
    fn gpos_alternative_features_do_not_accumulate_or_replace_defined_zero() {
        let table = multi_lookup_gpos(&[vec![0], vec![1]], &[vec![-40], vec![-25]]);
        assert_gpos_pair_and_ascii(&gpos_kerning_of(table), -40);
        let table = multi_lookup_gpos(&[vec![0], vec![1]], &[vec![0], vec![-25]]);
        assert_gpos_pair_and_ascii(&gpos_kerning_of(table), 0);

        // A feature omitting the pair has no authority over the next feature.
        let mut table = multi_lookup_gpos(&[vec![0], vec![1]], &[vec![-40], vec![-25]]);
        let lookup = test_lookup_offset(&table, 0);
        let subtable = lookup + usize::from(be_u16(&table, lookup + 6).unwrap());
        table[subtable + 22..subtable + 24].copy_from_slice(&200u16.to_be_bytes());
        assert_gpos_pair_and_ascii(&gpos_kerning_of(table), -25);
    }

    #[test]
    fn gpos_accumulation_clamps_only_the_final_sum() {
        for (values, expected) in [
            (vec![i16::MAX, i16::MAX, -i16::MAX], i16::MAX),
            (vec![i16::MIN, i16::MIN, i16::MAX], i16::MIN),
            (vec![i16::MAX, i16::MAX, i16::MIN, i16::MIN], -2),
            (vec![40, -15, -25], 0),
        ] {
            let indices: Vec<_> = (0..values.len()).map(|i| i as u16).collect();
            let adjustments: Vec<_> = values.into_iter().map(|value| vec![value]).collect();
            let table = multi_lookup_gpos(&[indices], &adjustments);
            assert_gpos_pair_and_ascii(&gpos_kerning_of(table), expected);
        }
    }

    #[test]
    fn gpos_expanded_lookup_fanout_shares_the_layout_budget() {
        let count = 40u16;
        let adjustments = vec![vec![-40, -1]; usize::from(count)];
        let mut table = multi_lookup_gpos(&[(0..count).collect()], &adjustments);
        let first = test_lookup_offset(&table, 0);
        let shared = first + usize::from(be_u16(&table, first + 6).unwrap());
        for index in 1..usize::from(count) {
            let lookup = test_lookup_offset(&table, index);
            table[lookup + 6..lookup + 8]
                .copy_from_slice(&u16::try_from(shared - lookup).unwrap().to_be_bytes());
        }
        // Unique trailers prevent whole-lookup dedup; each lookup's first
        // PairPos aliases the same bytes. Admission must charge the expanded
        // traversal rather than allowing an O(N*M) ASCII initialization graph.
        assert!(gpos_kerning_of(table).features.is_empty());
        let small = multi_lookup_gpos(&[vec![0, 1]], &adjustments[..2]);
        assert_gpos_pair_and_ascii(&gpos_kerning_of(small), -80);
    }

    #[test]
    fn gpos_expanded_feature_fanout_shares_the_layout_budget() {
        let mut adjustments = vec![vec![-40; 8]];
        adjustments.extend(vec![vec![-25]; 12]);
        let features: Vec<_> = (1..=12).map(|i| vec![0, i]).collect();
        let table = multi_lookup_gpos(&features, &adjustments);
        assert!(gpos_kerning_of(table).features.is_empty());
        let small = multi_lookup_gpos(&[vec![0, 1]], &adjustments);
        assert_gpos_pair_and_ascii(&gpos_kerning_of(small), -65);
    }

    #[test]
    fn gpos_shared_pair_sets_keep_each_distinct_left_glyph() {
        let mut d = Vec::new();
        for word in [1, 14, 4, 0, 2, 22, 22, 1, 2, 5, 6, 1, 7] {
            push16(&mut d, word);
        }
        push_i16(&mut d, -25);
        let st = parse_pair_subtable(&d, 0).expect("shared PairSet parses");
        assert_eq!(st.lookup(5, 7), Some(-25));
        assert_eq!(st.lookup(6, 7), Some(-25));
        assert_eq!(st.lookup(7, 7), None);
    }

    #[test]
    fn gpos_defined_zero_does_not_shadow_another_lookup() {
        let mut g = aliased_gpos_table(false);
        // First PairPos @58 has its xAdvance at +16.
        g[74..76].copy_from_slice(&0i16.to_be_bytes());
        let later = g.len();
        g[48..50].copy_from_slice(&u16::try_from(later - 42).unwrap().to_be_bytes());
        g.extend_from_slice(&gpos_table(1, 2, 0, 1)[44..]);
        let kern = gpos_kerning_of(g);
        assert_eq!(kern.subtables.len(), 2);
        assert_eq!(kern.pair(5, 6), -40);
        let mut emitted = Vec::new();
        kern.for_each_ascii_pair(u16::from, |l, r, value| emitted.push((l, r, value)));
        assert_eq!(emitted, [(5, 6, -40)]);
    }

    #[test]
    fn gpos_aggregate_matrix_budget_discards_partial_kerning() {
        // Two different PairPos headers overlap large matrix windows. The font
        // stores about 1.2 MB, but each header independently claims 600,000
        // matrix cells. Both fit the bytes; their aggregate exceeds the budget.
        let mut g = aliased_gpos_table(false);
        g.truncate(58);
        g[48..50].copy_from_slice(&32u16.to_be_bytes()); // second PairPos @74
        for word in [2, 32, 4, 0, 38, 38, 600, 1000] {
            push16(&mut g, word); // first PairPos @58, matrix @74
        }
        for word in [2, 16, 4, 0, 22, 22, 600, 1000] {
            push16(&mut g, word); // second PairPos @74, matrix @90
        }
        for word in [1, 1, 5, 1, 0, 0] {
            push16(&mut g, word); // shared coverage and empty class definition
        }
        g.resize(90 + 600_000 * 2, 0);

        // Each subtable is independently admissible with a fresh budget.
        for sub in [58, 74] {
            let st = parse_pair_subtable(&g, sub).expect("one matrix fits");
            assert_eq!(st.lookup(5, 6), Some(if sub == 58 { 2 } else { 1 }));
        }
        // Public font parsing must not retain only an arbitrary early prefix.
        let kern = gpos_kerning_of(g);
        assert!(kern.subtables.is_empty());
        assert_eq!(kern.pair(5, 6), 0);
    }

    #[test]
    fn gpos_empty_value_matrix_does_not_spend_its_class_product() {
        let mut d = Vec::new();
        for word in [2, 16, 0, 0, 22, 22, u16::MAX, u16::MAX, 1, 1, 5, 1, 0, 0] {
            push16(&mut d, word);
        }
        let mut budget = LayoutBudget::new();
        budget.spend(MAX_LAYOUT_WORK - 8).unwrap();
        let st = parse_pair_subtable_budgeted(&d, 0, &mut budget)
            .expect("empty value records require no matrix allocation");
        assert_eq!(st.lookup(5, 6), Some(0));
        assert!(!budget.exhausted());
    }

    #[test]
    fn gpos_class_arrays_share_the_layout_budget() {
        let mut d = Vec::new();
        for word in [1, 5, 3, 0, 1, 2] {
            push16(&mut d, word);
        }
        let mut budget = LayoutBudget::new();
        budget.spend(MAX_LAYOUT_WORK - 5).unwrap();
        assert!(parse_class_def_budgeted(&d, 0, &mut budget).is_some());
        assert!(parse_class_def_budgeted(&d, 0, &mut budget).is_none());
        assert!(budget.exhausted());
    }

    #[test]
    fn gpos_offsets_cannot_escape_the_declared_sfnt_table() {
        let mut tables = base_tables(
            2,
            2,
            1000,
            hmtx_long(&[(600, 0), (600, 0)]),
            cmap4_simple(&[]),
        );
        tables.push((b"GPOS", gpos_table(1, 2, 0, 1)));
        let mut bytes = sfnt(0x0001_0000, &tables);
        // Keep the physical bytes but declare only the GPOS header. Previously
        // feature/lookup offsets could still reach the undeclared trailing data.
        let record = 12 + (tables.len() - 1) * 16;
        bytes[record + 12..record + 16].copy_from_slice(&10u32.to_be_bytes());
        let font = Font::parse(bytes).expect("base font remains valid");
        assert!(font.gpos_kerning().subtables.is_empty());
    }

    // --- GSUB -----------------------------------------------------------

    #[test]
    fn gsub_extension_lookup_parses_greedy_ligatures() {
        let ligs = gsub_font(1, 4, 0);
        assert!(!ligs.is_empty());
        assert!(Ligatures::default().is_empty());
        assert_eq!(ligs.substitute(&[10, 11, 12]), vec![99]);
        assert_eq!(ligs.substitute(&[10, 11, 7]), vec![77, 7]);
        assert_eq!(ligs.substitute(&[10, 7]), vec![10, 7]);
        assert_eq!(
            ligs.substitute_with_spans(&[10, 11, 12, 10, 11]),
            vec![(99, 3), (77, 2)]
        );
    }

    #[test]
    fn substitute_with_spans_into_matches_allocating_variant() {
        let ligs = gsub_font(1, 4, 0);
        let corpora: [&[u16]; 7] = [
            &[],
            &[10, 11, 12, 10, 11],
            &[10, 11, 7],
            &[10, 7],
            &[99, 99, 99],
            &[10, 11, 12, 10, 11, 12, 10, 11],
            &[7, 8, 9, 10],
        ];
        // Start from a dirty buffer: the into-scratch variant must clear it,
        // and reuse across back-to-back calls must keep matching.
        let mut scratch = vec![(u16::MAX, usize::MAX); 4];
        for gids in corpora {
            let mut into = Vec::new();
            ligs.substitute_with_spans_into(gids, &mut into);
            assert_eq!(into, ligs.substitute_with_spans(gids));
            ligs.substitute_with_spans_into(gids, &mut scratch);
            assert_eq!(scratch, into);
        }
    }

    #[test]
    fn max_rule_len_reports_longest_rule() {
        // gsub_table registers 10 + [11, 12] -> 99 (3 glyphs) and
        // 10 + [11] -> 77 (2 glyphs), so the window is 3.
        assert_eq!(gsub_font(1, 4, 0).max_rule_len(), 3);
        // No rules: the window degenerates to 1 (every decision final).
        assert_eq!(Ligatures::default().max_rule_len(), 1);
    }

    #[test]
    fn gsub_skips_foreign_extensions_and_bad_lookup_indices() {
        // Extension wrapping a non-ligature lookup type is ignored.
        assert!(gsub_font(1, 2, 0).is_empty());
        // Extension subtable with an unknown format fails to resolve.
        assert!(gsub_font(2, 4, 0).is_empty());
        // A liga feature pointing past the lookup list is skipped.
        assert!(gsub_font(1, 4, 9).is_empty());
    }

    #[test]
    fn gsub_truncated_structures_yield_no_ligatures() {
        // Same cut points as the GPOS walker: the two table layouts share
        // their header/feature/lookup shape.
        for end in [16usize, 20, 22, 26, 28, 32, 34] {
            let mut g = gsub_table(1, 4, 0);
            g.truncate(end);
            assert!(gsub_ligatures_of(g).is_empty(), "end={end}");
        }
        // featureCount over-claim: phantom records break the walk after the
        // real record already registered its ligatures.
        let mut over = gsub_table(1, 4, 0);
        over[10..12].copy_from_slice(&12u16.to_be_bytes());
        assert_eq!(gsub_ligatures_of(over).substitute(&[10, 11]), vec![77]);
        // A direct non-ligature, non-extension lookup type is ignored.
        let mut direct = gsub_table(1, 4, 0);
        direct[28..30].copy_from_slice(&1u16.to_be_bytes());
        assert!(gsub_ligatures_of(direct).is_empty());
    }

    #[test]
    fn ligature_subst_skips_malformed_entries() {
        let mut rules: std::collections::BTreeMap<u16, Vec<LigRule>> =
            std::collections::BTreeMap::new();

        // Unknown subtable format: ignored outright.
        parse_ligature_subst(&[0, 2, 0, 0], 0, &mut rules);
        assert!(rules.is_empty());

        // Header reads running off the end return without any rules.
        parse_ligature_subst(&[], 0, &mut rules); // no format
        parse_ligature_subst(&[0, 1], 0, &mut rules); // no coverage offset
        parse_ligature_subst(&[0, 1, 0, 8], 0, &mut rules); // no ligSetCount
        parse_ligature_subst(&[0, 1, 0, 6, 0, 1, 0, 3], 0, &mut rules); // coverage fmt 3
        assert!(rules.is_empty());

        // LigatureSet offset far past the data: no rules.
        let mut d = Vec::new();
        push16(&mut d, 1); // substFormat
        push16(&mut d, 8); // coverage @8
        push16(&mut d, 1); // ligSetCount
        push16(&mut d, 0x4000); // ligatureSet: far past the end
        push16(&mut d, 1); // coverage format
        push16(&mut d, 1);
        push16(&mut d, 10);
        parse_ligature_subst(&d, 0, &mut rules);
        assert!(rules.is_empty());

        // ligSetCount 2 with a single-glyph coverage: the second set has no
        // coverage glyph, the first still parses (10, 11) -> 77.
        let mut d2 = Vec::new();
        push16(&mut d2, 1); // substFormat
        push16(&mut d2, 20); // coverage @20
        push16(&mut d2, 2); // ligSetCount
        push16(&mut d2, 10); // set[0] @10
        push16(&mut d2, 10); // set[1] (never reached)
        push16(&mut d2, 1); // ligatureCount
        push16(&mut d2, 4); // ligature @14
        push16(&mut d2, 77); // ligatureGlyph
        push16(&mut d2, 2); // componentCount
        push16(&mut d2, 11); // component[1]
        push16(&mut d2, 1); // coverage format
        push16(&mut d2, 1);
        push16(&mut d2, 10);
        parse_ligature_subst(&d2, 0, &mut rules);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[&10].len(), 1);
        assert_eq!(rules[&10][0].components, vec![11]);
        assert_eq!(rules[&10][0].ligature, 77);

        // Zero component count, comp-count/glyph reads past the end, and a
        // truncated component array: each entry drops without a rule.
        rules.clear();
        let mut d3 = Vec::new();
        push16(&mut d3, 1); // substFormat
        push16(&mut d3, 8); // coverage @8
        push16(&mut d3, 1); // ligSetCount
        push16(&mut d3, 14); // ligatureSet @14
        push16(&mut d3, 1); // coverage format
        push16(&mut d3, 1);
        push16(&mut d3, 10);
        push16(&mut d3, 4); // ligatureCount
        push16(&mut d3, 10); // @24: zero componentCount
        push16(&mut d3, 20); // @34: componentCount past the end
        push16(&mut d3, 0x4000); // unreadable ligature glyph
        push16(&mut d3, 14); // @28: component array past the end
        push16(&mut d3, 33); // ligature @24
        push16(&mut d3, 0); // componentCount 0
        push16(&mut d3, 88); // ligature @28
        push16(&mut d3, 5); // componentCount 5, components cut off
        push16(&mut d3, 11);
        push16(&mut d3, 12);
        assert_eq!(d3.len(), 36);
        parse_ligature_subst(&d3, 0, &mut rules);
        assert!(rules.is_empty());
    }

    #[test]
    fn ligature_subst_work_cap_stops_aliased_sets() {
        // Two ligature sets alias one set whose declared count is huge and
        // whose offset array is entirely missing. With 65 535 the ceiling
        // trips between the sets; with 65 534 inside the second one.
        for lig_count in [65_535u16, 65_534] {
            let mut d = Vec::new();
            push16(&mut d, 1); // substFormat
            push16(&mut d, 10); // coverage @10
            push16(&mut d, 2); // ligSetCount
            push16(&mut d, 18); // set[0] @18
            push16(&mut d, 18); // set[1]: aliases set[0]
            push16(&mut d, 1); // coverage format
            push16(&mut d, 2);
            push16(&mut d, 10);
            push16(&mut d, 11);
            push16(&mut d, lig_count); // every ligature offset is unreadable
            let mut rules: std::collections::BTreeMap<u16, Vec<LigRule>> =
                std::collections::BTreeMap::new();
            parse_ligature_subst(&d, 0, &mut rules);
            assert!(rules.is_empty(), "lig_count={lig_count}");
        }
    }

    /// Build a table whose distinct type-4 subtables share one lookup.
    fn bounded_gsub_table(subtables: &[Vec<u8>]) -> Vec<u8> {
        let mut table = Vec::new();
        push32(&mut table, 0x0001_0000);
        push16(&mut table, 0);
        push16(&mut table, 10);
        push16(&mut table, 24);
        push16(&mut table, 1);
        table.extend_from_slice(b"liga");
        push16(&mut table, 8);
        push16(&mut table, 0);
        push16(&mut table, 1);
        push16(&mut table, 0);
        push16(&mut table, 1);
        push16(&mut table, 4);
        push16(&mut table, 4);
        push16(&mut table, 0);
        push16(&mut table, u16::try_from(subtables.len()).unwrap());
        let mut offset = 6 + 2 * subtables.len();
        for subtable in subtables {
            push16(&mut table, u16::try_from(offset).unwrap());
            offset += subtable.len();
        }
        for subtable in subtables {
            table.extend_from_slice(subtable);
        }
        table
    }

    fn bounded_ligature_subtable(first: u16, ligature: u16, components: &[u16]) -> Vec<u8> {
        let mut table = Vec::new();
        for value in [1, 8, 1, 14, 1, 1, first, 1, 4, ligature] {
            push16(&mut table, value);
        }
        push16(&mut table, u16::try_from(components.len() + 1).unwrap());
        for &glyph in components {
            push16(&mut table, glyph);
        }
        table
    }

    /// Every distinct ligature record starts one word later in the same
    /// backing array. The input stays small while its claimed retained
    /// component count grows as rule_count * (component_count - 1).
    fn overlapping_ligature_components(rule_count: u16, component_count: u16) -> Vec<u8> {
        let mut table = Vec::new();
        for value in [1, 8, 1, 14, 1, 1, 10, rule_count] {
            push16(&mut table, value);
        }
        for i in 0..rule_count {
            push16(&mut table, 2 + 2 * rule_count + 2 * i);
        }
        for _ in 0..usize::from(rule_count) + usize::from(component_count) {
            push16(&mut table, component_count);
        }
        table
    }

    #[test]
    fn gsub_component_amplification_refuses_the_complete_feature() {
        let ordinary = bounded_ligature_subtable(10, 77, &[11]);
        let amplified = overlapping_ligature_components(300, 4096);
        let table = bounded_gsub_table(&[ordinary, amplified]);
        assert!(table.len() < 12_000);
        let ligatures = gsub_ligatures_of(table);
        assert!(ligatures.is_empty());
        assert_eq!(
            ligatures.substitute(&[10, 11]),
            vec![10, 11],
            "budget refusal must not retain the earlier ordinary rule"
        );
    }

    #[test]
    fn gsub_component_budget_is_shared_across_distinct_subtables() {
        let subtable = overlapping_ligature_components(140, 4096);
        let one = gsub_ligatures_of(bounded_gsub_table(std::slice::from_ref(&subtable)));
        assert_eq!(one.rules[&10].len(), 140);
        assert_eq!(one.max_rule_len(), 4096);
        let mut input = vec![4096; 4096];
        input[0] = 10;
        assert_eq!(one.substitute(&input), vec![4096]);
        let both = gsub_ligatures_of(bounded_gsub_table(&[subtable.clone(), subtable]));
        assert!(both.is_empty(), "each subtable must use the same budget");
    }

    #[test]
    fn gsub_feature_lookup_and_subtable_aliases_retain_one_rule() {
        let features = 64u16;
        let lookups = 16u16;
        let subtables = 32u16;
        let mut table = Vec::new();
        let feature_body = 10 + 2 + 6 * features;
        let lookup_list = feature_body + 4 + 2 * lookups;
        push32(&mut table, 0x0001_0000);
        push16(&mut table, 0);
        push16(&mut table, 10);
        push16(&mut table, lookup_list);
        push16(&mut table, features);
        for _ in 0..features {
            table.extend_from_slice(b"liga");
            push16(&mut table, feature_body - 10);
        }
        push16(&mut table, 0);
        push16(&mut table, lookups);
        for index in 0..lookups {
            push16(&mut table, index);
        }
        push16(&mut table, lookups);
        for _ in 0..lookups {
            push16(&mut table, 2 + 2 * lookups);
        }
        push16(&mut table, 4);
        push16(&mut table, 0);
        push16(&mut table, subtables);
        for _ in 0..subtables {
            push16(&mut table, 6 + 2 * subtables);
        }
        table.extend_from_slice(&bounded_ligature_subtable(10, 77, &[11, 12]));
        let ligatures = gsub_ligatures_of(table);
        assert_eq!(ligatures.rules[&10].len(), 1);
        assert_eq!(ligatures.substitute(&[10, 11, 12]), vec![77]);
    }

    #[test]
    fn gsub_ligature_record_aliases_retain_one_component_vector() {
        let mut table = Vec::new();
        for value in [1, 8, 1, 14, 1, 1, 10, 64] {
            push16(&mut table, value);
        }
        for _ in 0..64 {
            push16(&mut table, 130);
        }
        push16(&mut table, 77);
        push16(&mut table, 1025);
        for _ in 0..1024 {
            push16(&mut table, 11);
        }
        let ligatures = gsub_ligatures_of(bounded_gsub_table(&[table]));
        assert_eq!(ligatures.rules[&10].len(), 1);
        assert_eq!(ligatures.max_rule_len(), 1025);
        let mut input = vec![11; 1025];
        input[0] = 10;
        assert_eq!(ligatures.substitute(&input), vec![77]);
    }

    #[test]
    fn gsub_extension_aliases_resolve_before_deduplication() {
        let mut table = gsub_table(1, 4, 0);
        table[32..34].copy_from_slice(&2u16.to_be_bytes());
        // Grow the offset array, then insert a second extension wrapper.
        drop(table.splice(36..36, [0, 18]));
        table[34..36].copy_from_slice(&10u16.to_be_bytes());
        drop(table.splice(46..46, [0, 1, 0, 4, 0, 0, 0, 8]));
        table[42..46].copy_from_slice(&16u32.to_be_bytes());
        let ligatures = gsub_ligatures_of(table);
        assert_eq!(ligatures.rules[&10].len(), 2);
        assert_eq!(ligatures.substitute(&[10, 11, 12, 10, 11]), vec![99, 77]);
    }

    #[test]
    fn gsub_shared_suffixes_keep_distinct_first_glyphs_and_source_order() {
        let mut shared = Vec::new();
        for value in [1, 10, 2, 18, 18, 1, 2, 10, 20, 1, 4, 77, 2, 11] {
            push16(&mut shared, value);
        }
        let later = bounded_ligature_subtable(10, 88, &[11]);
        let first = gsub_ligatures_of(bounded_gsub_table(&[shared.clone(), later.clone()]));
        assert_eq!(first.substitute(&[10, 11, 20, 11]), vec![77, 77]);
        assert_eq!(first.rules[&10].len(), 2);
        assert_eq!(first.rules[&20].len(), 1);
        let reverse = gsub_ligatures_of(bounded_gsub_table(&[later, shared]));
        assert_eq!(reverse.substitute(&[10, 11, 20, 11]), vec![88, 77]);
    }

    #[test]
    fn gsub_offsets_cannot_read_past_the_declared_sfnt_table() {
        let mut tables = base_tables(
            2,
            2,
            1000,
            hmtx_long(&[(600, 0), (600, 0)]),
            cmap4_simple(&[]),
        );
        tables.push((b"GSUB", gsub_table(1, 4, 0)));
        let mut bytes = sfnt(0x0001_0000, &tables);
        let count = be_u16(&bytes, 4).unwrap();
        let record = (0..usize::from(count))
            .map(|index| 12 + 16 * index)
            .find(|&record| &bytes[record..record + 4] == b"GSUB")
            .unwrap();
        bytes[record + 12..record + 16].copy_from_slice(&36u32.to_be_bytes());
        let font = Font::parse(bytes).unwrap();
        assert!(
            font.gsub_ligatures().is_empty(),
            "bytes after the declared GSUB boundary are not layout data"
        );
    }

    // --- fvar / avar --------------------------------------------------------

    fn f32_to_fixed(v: f32) -> i32 {
        (f64::from(v) * 65536.0).round() as i32
    }

    fn f32_to_f2dot14(v: f32) -> i16 {
        (v * 16384.0).round() as i16
    }

    fn push_i32(out: &mut Vec<u8>, v: i32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    /// `fvar` with `axes` of `(tag, min, default, max, name_id)` and named
    /// instances of `(subfamily_name_id, coords_in_user_space)`.
    fn fvar_table(
        axes: &[(&[u8; 4], f32, f32, f32, u16)],
        instances: &[(u16, &[f32])],
        with_ps_name: bool,
    ) -> Vec<u8> {
        let axis_count = u16::try_from(axes.len()).unwrap();
        let instance_count = u16::try_from(instances.len()).unwrap();
        let instance_size = 4 + 4 * axis_count + u16::from(with_ps_name) * 2;
        let mut t = Vec::new();
        push16(&mut t, 1); // major
        push16(&mut t, 0); // minor
        push16(&mut t, 16); // axesArrayOffset
        push16(&mut t, 0); // reserved
        push16(&mut t, axis_count);
        push16(&mut t, 20); // axisSize
        push16(&mut t, instance_count);
        push16(&mut t, instance_size);
        for &(tag, min, default, max, name_id) in axes {
            t.extend_from_slice(&tag[..]);
            push_i32(&mut t, f32_to_fixed(min));
            push_i32(&mut t, f32_to_fixed(default));
            push_i32(&mut t, f32_to_fixed(max));
            push16(&mut t, 0); // flags
            push16(&mut t, name_id);
        }
        for &(name_id, coords) in instances {
            push16(&mut t, name_id);
            push16(&mut t, 0); // flags
            for &c in coords {
                push_i32(&mut t, f32_to_fixed(c));
            }
            if with_ps_name {
                push16(&mut t, name_id.saturating_add(1000));
            }
        }
        t
    }

    /// Identity or custom `avar` maps, one `&[(from, to)]` per axis.
    fn avar_table(maps: &[&[(f32, f32)]]) -> Vec<u8> {
        let mut t = Vec::new();
        push16(&mut t, 1); // major
        push16(&mut t, 0); // minor
        push16(&mut t, 0); // reserved
        push16(&mut t, u16::try_from(maps.len()).unwrap());
        for axis in maps {
            push16(&mut t, u16::try_from(axis.len()).unwrap());
            for &(from, to) in *axis {
                push_i16(&mut t, f32_to_f2dot14(from));
                push_i16(&mut t, f32_to_f2dot14(to));
            }
        }
        t
    }

    fn variation_font(fvar: Vec<u8>, avar: Option<Vec<u8>>) -> Font {
        let mut tables = base_tables(1, 1, 1000, hmtx_long(&[(500, 0)]), cmap4_simple(&[]));
        tables.push((b"fvar", fvar));
        if let Some(avar) = avar {
            tables.push((b"avar", avar));
        }
        parse(&tables)
    }

    /// Project-authored OFL test face: one `wght` axis 100..400..900, Regular
    /// (400) and Bold (700) named instances, identity `avar`.
    fn fmd_test_vf_bytes() -> Vec<u8> {
        let fvar = fvar_table(
            &[(b"wght", 100.0, 400.0, 900.0, 256)],
            &[(258, &[400.0]), (259, &[700.0])],
            true,
        );
        let avar = avar_table(&[&[(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]]);
        let mut tables = base_tables(1, 1, 1000, hmtx_long(&[(500, 0)]), cmap4_simple(&[]));
        tables.push((b"fvar", fvar));
        tables.push((b"avar", avar));
        sfnt(0x0001_0000, &tables)
    }

    fn log_check(id: &str, subject: &str, ok: bool) {
        eprintln!(
            "check id={id} subject={subject} outcome={}",
            if ok { "PASS" } else { "FAIL" }
        );
        assert!(ok, "{id}: {subject}");
    }

    #[test]
    fn fvar_axes_tags_and_named_instances() {
        let font = variation_font(
            fvar_table(
                &[
                    (b"wght", 100.0, 400.0, 900.0, 256),
                    (b"wdth", 75.0, 100.0, 125.0, 257),
                ],
                &[(258, &[400.0, 100.0]), (259, &[700.0, 100.0])],
                true,
            ),
            None,
        );
        let axes = font.axes();
        log_check("gk3v.1.axes.count", "two axes", axes.len() == 2);
        log_check(
            "gk3v.1.axes.wght",
            "first tag wght",
            axes[0].tag == *b"wght",
        );
        log_check(
            "gk3v.1.axes.wdth",
            "second tag wdth",
            axes[1].tag == *b"wdth",
        );
        let wght = font.instance_bounds(*b"wght").expect("wght present");
        log_check(
            "gk3v.1.bounds.wght",
            "wght 100/400/900",
            (wght.min - 100.0).abs() < 1e-4
                && (wght.default - 400.0).abs() < 1e-4
                && (wght.max - 900.0).abs() < 1e-4,
        );
        log_check(
            "gk3v.1.bounds.missing",
            "unknown tag is None",
            font.instance_bounds(*b"opsz").is_none(),
        );
        let inst = font.named_instances();
        log_check("gk3v.1.inst.count", "two named instances", inst.len() == 2);
        log_check(
            "gk3v.1.inst.regular",
            "Regular at wght=400",
            inst[0].subfamily_name_id == 258
                && (inst[0].coordinates[0] - 400.0).abs() < 1e-4
                && inst[0].postscript_name_id == Some(1258),
        );
        log_check(
            "gk3v.1.inst.bold",
            "Bold at wght=700",
            inst[1].subfamily_name_id == 259 && (inst[1].coordinates[0] - 700.0).abs() < 1e-4,
        );
        log_check(
            "gk3v.1.static",
            "static face has no axes",
            parse(&base_tables(
                1,
                1,
                1000,
                hmtx_long(&[(500, 0)]),
                cmap4_simple(&[]),
            ))
            .axes()
            .is_empty(),
        );
    }

    #[test]
    fn avar_clamp_edges_map_to_endpoints() {
        // Compress the positive side: 0.5 → 0.25, endpoints stay ±1.
        let font = variation_font(
            fvar_table(&[(b"wght", 100.0, 400.0, 900.0, 256)], &[], false),
            Some(avar_table(&[&[
                (-1.0, -1.0),
                (0.0, 0.0),
                (0.5, 0.25),
                (1.0, 1.0),
            ]])),
        );
        let below = font.normalized_axis(*b"wght", 0.0);
        let at_min = font.normalized_axis(*b"wght", 100.0);
        let at_def = font.normalized_axis(*b"wght", 400.0);
        let at_max = font.normalized_axis(*b"wght", 900.0);
        let above = font.normalized_axis(*b"wght", 2000.0);
        log_check(
            "gk3v.1.avar.below",
            "below-min → -1",
            below.is_some_and(|v| (v + 1.0).abs() < 1e-4),
        );
        log_check(
            "gk3v.1.avar.min",
            "min → -1",
            at_min.is_some_and(|v| (v + 1.0).abs() < 1e-4),
        );
        log_check(
            "gk3v.1.avar.default",
            "default → 0",
            at_def.is_some_and(|v| v.abs() < 1e-4),
        );
        log_check(
            "gk3v.1.avar.max",
            "max → +1",
            at_max.is_some_and(|v| (v - 1.0).abs() < 1e-4),
        );
        log_check(
            "gk3v.1.avar.above",
            "above-max → +1",
            above.is_some_and(|v| (v - 1.0).abs() < 1e-4),
        );
        // Mid-positive user 650 is halfway 400→900 → 0.5, avar compresses to 0.25.
        let mid = font.normalized_axis(*b"wght", 650.0);
        log_check(
            "gk3v.1.avar.mid",
            "650 → avar(0.5)=0.25",
            mid.is_some_and(|v| (v - 0.25).abs() < 1e-3),
        );
    }

    #[test]
    fn fvar_avar_truncation_and_hostile_headers() {
        let good = fvar_table(&[(b"wght", 100.0, 400.0, 900.0, 256)], &[], false);
        let font = variation_font(good[..10].to_vec(), None);
        log_check(
            "gk3v.1.trunc.header",
            "truncated fvar header → no axes",
            font.axes().is_empty(),
        );

        let mut bad_ver = good.clone();
        bad_ver[0..2].copy_from_slice(&2u16.to_be_bytes());
        log_check(
            "gk3v.1.trunc.version",
            "fvar major!=1 → no axes",
            variation_font(bad_ver, None).axes().is_empty(),
        );

        let mut tiny_axis = good.clone();
        tiny_axis[10..12].copy_from_slice(&8u16.to_be_bytes());
        log_check(
            "gk3v.1.trunc.axisSize",
            "axisSize < 20 → no axes",
            variation_font(tiny_axis, None).axes().is_empty(),
        );

        // avar axisCount mismatch is ignored; fvar still parses.
        let mismatched = variation_font(
            fvar_table(&[(b"wght", 100.0, 400.0, 900.0, 256)], &[], false),
            Some(avar_table(&[
                &[(-1.0, -1.0), (1.0, 1.0)],
                &[(-1.0, -1.0), (1.0, 1.0)],
            ])),
        );
        log_check(
            "gk3v.1.avar.mismatch",
            "avar axisCount mismatch → identity",
            mismatched.axes().len() == 1
                && mismatched
                    .normalized_axis(*b"wght", 100.0)
                    .is_some_and(|v| (v + 1.0).abs() < 1e-4),
        );
    }

    #[test]
    fn fvar_avar_lcg_mutation_never_panics() {
        let base = fmd_test_vf_bytes();
        let mut state = 0xC0FF_EE00u64;
        let mut lcg = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize
        };
        for round in 0..128 {
            let mut mutated = base.clone();
            for _ in 0..8 {
                let pos = lcg() % mutated.len();
                let bit = 1u8 << (lcg() % 8);
                mutated[pos] ^= bit;
            }
            let outcome = std::panic::catch_unwind(move || {
                if let Ok(font) = Font::parse(mutated) {
                    let _ = font.axes();
                    let _ = font.named_instances();
                    let _ = font.instance_bounds(*b"wght");
                    let _ = font.normalized_axis(*b"wght", 0.0);
                    let _ = font.normalized_axis(*b"wght", 400.0);
                    let _ = font.normalized_axis(*b"wght", 9999.0);
                }
            });
            log_check(
                "gk3v.1.lcg",
                &format!("round {round} no panic"),
                outcome.is_ok(),
            );
        }
        for cut in (0..base.len()).step_by(7) {
            let truncated = base[..cut].to_vec();
            let outcome = std::panic::catch_unwind(move || {
                if let Ok(font) = Font::parse(truncated) {
                    let _ = font.axes();
                    let _ = font.normalized_axis(*b"wght", 100.0);
                }
            });
            log_check(
                "gk3v.1.trunc.sweep",
                &format!("cut {cut} no panic"),
                outcome.is_ok(),
            );
        }
    }

    #[test]
    fn fmd_test_vf_fixture_round_trip() {
        let bytes = fmd_test_vf_bytes();
        let committed = include_bytes!("../fonts/test-variable/FmdTestVF.ttf");
        log_check(
            "gk3v.1.fixture.bytes",
            "committed TTF matches generator",
            bytes.as_slice() == committed,
        );
        let font = Font::parse(bytes).expect("test VF parses");
        log_check(
            "gk3v.1.fixture.axes",
            "committed-shape VF has wght",
            font.axes().len() == 1 && font.axes()[0].tag == *b"wght",
        );
        log_check(
            "gk3v.1.fixture.inst",
            "Regular + Bold instances",
            font.named_instances().len() == 2,
        );
        if std::env::var("FMD_DUMP_TEST_VF").ok().as_deref() == Some("1") {
            std::fs::write("/tmp/FmdTestVF.ttf", fmd_test_vf_bytes()).unwrap();
            eprintln!("check id=gk3v.1.dump subject=/tmp/FmdTestVF.ttf outcome=PASS");
        }
    }
}
