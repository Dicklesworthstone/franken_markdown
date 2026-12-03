//! Embedded ICC v2 source profiles for four-component JPEGs.
//!
//! ICC's JPEG convention uses numbered APP2 fragments before the first scan.
//! Keep only complete, unambiguous profiles with supported CMYK-to-PCS lookup
//! tables. The reader still receives the original JPEG and Adobe decode array.

use std::collections::{BTreeMap, BTreeSet};

use super::{PdfImageColor, PdfImageData, parse_jpeg_header_with_segments};

#[derive(Default)]
struct Fragments<'a> {
    parts: Vec<Option<&'a [u8]>>,
    invalid: bool,
}

impl<'a> Fragments<'a> {
    fn observe(&mut self, marker: u8, segment: &'a [u8]) {
        if marker != 0xe2 || self.invalid {
            return;
        }
        let Some(fields) = segment.strip_prefix(b"ICC_PROFILE\0") else {
            return;
        };
        let [sequence, count, data @ ..] = fields else {
            self.invalid = true;
            return;
        };
        let index = usize::from(*sequence);
        let count = usize::from(*count);
        if index == 0 || index > count || data.is_empty() {
            self.invalid = true;
            return;
        }
        if self.parts.is_empty() {
            self.parts.resize(count, None);
        }
        if count != self.parts.len() || self.parts[index - 1].replace(data).is_some() {
            self.invalid = true;
        }
    }

    fn assemble(self) -> Option<Vec<u8>> {
        if self.invalid || self.parts.is_empty() {
            return None;
        }
        // JPEG's 255-fragment limit already bounds the total to under 16 MiB.
        // Enforce the declared size before allocating the contiguous copy.
        let total = self
            .parts
            .iter()
            .try_fold(0usize, |n, part| n.checked_add(part.as_ref()?.len()))?;
        let mut header = [0; 4];
        let mut filled = 0usize;
        for part in self.parts.iter().flatten() {
            let take = (4 - filled).min(part.len());
            header[filled..filled + take].copy_from_slice(&part[..take]);
            filled += take;
            if filled == 4 {
                break;
            }
        }
        if filled != 4 || usize::try_from(u32::from_be_bytes(header)).ok()? != total {
            return None;
        }
        let mut profile = Vec::with_capacity(total);
        for part in self.parts.into_iter().flatten() {
            profile.extend_from_slice(part);
        }
        source_profile(&profile)?;
        Some(profile)
    }
}

fn word(bytes: &[u8], offset: usize) -> Option<usize> {
    let data = bytes.get(offset..offset.checked_add(4)?)?;
    usize::try_from(u32::from_be_bytes(data.try_into().ok()?)).ok()
}

// ICC.1 v2 lut8Type and lut16Type. Check the entire pair of one-dimensional
// curve sets and the four-dimensional colour lookup table before admission.
fn lut(data: &[u8], inputs: u8, outputs: u8, xyz_input: bool) -> Option<()> {
    let grid = usize::from(*data.get(10)?);
    if data.get(8..10)? != [inputs, outputs] || grid < 2 || data.get(11)? != &0 {
        return None;
    }
    // ICC.1 permits a matrix other than identity only when the LUT input is XYZ.
    if !xyz_input {
        for (i, value) in data.get(12..48)?.as_chunks::<4>().0.iter().enumerate() {
            let expected = if i % 4 == 0 { 0x0001_0000u32 } else { 0 };
            if *value != expected.to_be_bytes() {
                return None;
            }
        }
    }
    let (header, width, entries_in, entries_out) = match data.get(..4)? {
        b"mft1" => (48usize, 1usize, 256usize, 256usize),
        b"mft2" => {
            let count = |offset: usize| {
                let pair = data.get(offset..offset + 2)?.try_into().ok()?;
                Some(usize::from(u16::from_be_bytes(pair)))
            };
            let (ni, no) = (count(48)?, count(50)?);
            if !(2..=4096).contains(&ni) || !(2..=4096).contains(&no) {
                return None;
            }
            (52, 2, ni, no)
        }
        _ => return None,
    };
    let samples = grid
        .checked_pow(u32::from(inputs))?
        .checked_mul(usize::from(outputs))?;
    let curves = usize::from(inputs) * entries_in + usize::from(outputs) * entries_out;
    let entries = samples.checked_add(curves)?;
    (header.checked_add(width.checked_mul(entries)?)? == data.len()).then_some(())
}

fn ascii_text(data: &[u8]) -> Option<()> {
    let text = data.strip_suffix(&[0])?;
    (text.is_ascii() && !text.contains(&0)).then_some(())
}

fn source_profile(profile: &[u8]) -> Option<()> {
    let date = profile.get(24..36)?.as_chunks::<2>().0;
    let [year, month, day, hour, minute, second] = date else {
        return None;
    };
    let (year, month, day) = (
        u16::from_be_bytes(*year),
        u16::from_be_bytes(*month),
        u16::from_be_bytes(*day),
    );
    let days = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if year == 0
        || !(1..=days).contains(&day)
        || u16::from_be_bytes(*hour) > 23
        || u16::from_be_bytes(*minute) > 59
        || u16::from_be_bytes(*second) > 59
        || word(profile, 0)? != profile.len()
        || !matches!(profile.get(8..12)?, [2, 0x00 | 0x10 | 0x20 | 0x30 | 0x40, 0, 0])
        || !matches!(profile.get(12..16)?, b"scnr" | b"prtr")
        || profile.get(16..20)? != b"CMYK"
        || !matches!(profile.get(20..24)?, b"Lab " | b"XYZ ")
        || profile.get(36..40)? != b"acsp"
        || word(profile, 44)? & 0xfffc != 0
        || word(profile, 60)? & !0x0f != 0
        || word(profile, 64)? > 3
        // ICC v2 reserves the entire tail, including the location of the v4 profile ID.
        || profile.get(84..128)?.iter().any(|&byte| byte != 0)
        || profile.get(68..80)? != b"\x00\x00\xf6\xd6\x00\x01\x00\x00\x00\x00\xd3\x2d"
    {
        return None;
    }
    let xyz_pcs = profile.get(20..24)? == b"XYZ ";
    let count = word(profile, 128)?;
    // Even large production profiles typically have only tens of tags.
    if !(4..=4096).contains(&count) {
        return None;
    }
    let end = 132 + count * 12;
    let directory = profile.get(132..end)?;
    let mut names = BTreeSet::new();
    let mut extents = BTreeSet::new();
    for tag in directory.as_chunks::<12>().0 {
        let name: &[u8; 4] = tag.get(..4)?.try_into().ok()?;
        let offset = word(tag, 4)?;
        let size = word(tag, 8)?;
        if !names.insert(*name) || offset < end || !offset.is_multiple_of(4) || size < 8 {
            return None;
        }
        let limit = offset.checked_add(size)?;
        let data = profile.get(offset..limit)?;
        extents.insert((offset, limit));
        if data.get(4..8)? != [0u8; 4] {
            return None;
        }
        match name {
            b"A2B0" | b"A2B1" | b"A2B2" => lut(data, 4, 3, false)?,
            b"B2A0" | b"B2A1" | b"B2A2" => lut(data, 3, 4, xyz_pcs)?,
            b"gamt" => lut(data, 3, 1, xyz_pcs)?,
            b"wtpt" => {
                if data.get(..4)? != b"XYZ "
                    || data.len() != 20
                    || word(data, 12)? == 0
                    || [8, 12, 16].iter().any(|&i| data[i] >= 128)
                {
                    return None;
                }
            }
            b"cprt" => {
                if data.get(..4)? != b"text" {
                    return None;
                }
                ascii_text(data.get(8..)?)?;
            }
            b"desc" => {
                let len = word(data, 8)?;
                let ascii_end = 12usize.checked_add(len)?;
                if data.get(..4)? != b"desc" {
                    return None;
                }
                ascii_text(data.get(12..ascii_end)?)?;
                let utf16_count = word(data, ascii_end.checked_add(4)?)?;
                let mac = ascii_end
                    .checked_add(8)?
                    .checked_add(utf16_count.checked_mul(2)?)?;
                if mac.checked_add(70)? > data.len()
                    || (utf16_count != 0 && data.get(mac - 2..mac)? != [0, 0])
                    || *data.get(mac + 2)? > 67
                {
                    return None;
                }
            }
            _ => {}
        }
    }
    // Different tags can share an entire payload, but cannot overlap partially.
    let mut previous_end = end;
    for (start, limit) in extents {
        if start < previous_end {
            return None;
        }
        previous_end = limit;
    }
    let required = [*b"desc", *b"cprt", *b"wtpt", *b"A2B0"];
    if !required.iter().all(|tag| names.contains(tag)) {
        return None;
    }
    if profile.get(12..16)? == b"prtr" {
        let required = [*b"A2B1", *b"A2B2", *b"B2A0", *b"B2A1", *b"B2A2", *b"gamt"];
        if !required.iter().all(|tag| names.contains(tag)) {
            return None;
        }
    }
    Some(())
}

#[derive(Default)]
pub(super) struct Profiles {
    pub(super) by_image: BTreeMap<usize, usize>,
    pub(super) by_bytes: BTreeMap<Vec<u8>, usize>,
}

impl Profiles {
    pub(super) fn collect(images: &[PdfImageData], archival: bool) -> crate::error::Result<Self> {
        let mut profiles = Self::default();
        for (index, image) in images
            .iter()
            .enumerate()
            .filter(|(_, image)| image.color == PdfImageColor::Cmyk)
        {
            let mut fragments = Fragments::default();
            let valid = parse_jpeg_header_with_segments(&image.data, |kind, segment| {
                fragments.observe(kind, segment);
            });
            if let Some(profile) = valid.and_then(|_| fragments.assemble()) {
                let next = profiles.by_bytes.len();
                let id = *profiles.by_bytes.entry(profile).or_insert(next);
                profiles.by_image.insert(index, id);
            } else if archival {
                return Err(crate::pdfa::pdfa_reject(
                    "pdf_a_cmyk_image",
                    "PDF/A-2b requires a supported embedded CMYK ICC source profile; \
                     provide an ICC v2 LUT profile, convert the image to RGB before export or omit --pdf-a",
                ));
            }
        }
        Ok(profiles)
    }
}
