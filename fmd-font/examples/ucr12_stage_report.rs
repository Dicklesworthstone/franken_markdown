//! Reproducible FrankenOS UCR-12 public-interface consumer report.
//!
//! Exercises Stage G2 (quadratic `glyf` + cubic CFF1 outline export + corrupt
//! contour negative controls), Stage G3 (bounded `latn` + `arab` RTL shaping,
//! FriBidi bidi resolution, cursor motion, and logical<->visual selection
//! round-trips), and Stage G4 (tracked unsupported script/control inventory)
//! strictly through `fmd_font`'s public API with zero extra dependencies.
//!
//! Replay:
//!   cargo run --locked -p fmd-font --example ucr12_stage_report

use fmd_font::CaretAffinity::{Leading, Trailing};
use fmd_font::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
use fmd_font::outline::OutlineError;
use fmd_font::shaping::{ShapeErrorKind, ShapeOptions};
use fmd_font::text_run::bidi::{BidiLine, BidiParagraph, LineError};
use fmd_font::{Font, FontId, FontOrigin, SubsetErrorKind};

const PLEX_TTF: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const CID_F3_OTF: &[u8] = include_bytes!("../fonts/test-cid-cff/FmdCidFormat3.otf");
const FONT_SHELL_TTF: &[u8] = include_bytes!("../fonts/test-collection/FmdCollectionTrueType.ttf");
const SHAPING_TTF: &[u8] = include_bytes!("../fonts/test-shaping/FmdShaping.ttf");
const PARAGRAPH_TSV: &str = include_str!("../fonts/test-bidi/paragraph-reference.tsv");
const NOTO_NASKH_TTF: &[u8] =
    include_bytes!("../fonts/test-noto-naskh/NotoNaskhArabic-Regular.ttf");
const NOTO_NASKH_TSV: &str = include_str!("../fonts/test-noto-naskh/harfbuzz-reference.tsv");
const NOTO_KUFI_TTF: &[u8] = include_bytes!("../fonts/test-noto-kufi/NotoKufiArabic-Regular.ttf");
const NOTO_KUFI_TSV: &str = include_str!("../fonts/test-noto-kufi/harfbuzz-reference.tsv");

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (slot, word) in w[..16].iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

fn replace_sfnt_table(bytes: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) -> Result<(), String> {
    let count = u16::from_be_bytes([
        *bytes.get(4).ok_or("truncated sfnt")?,
        *bytes.get(5).ok_or("truncated sfnt")?,
    ]);
    let record = (0..usize::from(count))
        .map(|i| 12 + i * 16)
        .find(|&at| bytes.get(at..at + 4) == Some(tag.as_slice()))
        .ok_or_else(|| format!("missing table {:?}", std::str::from_utf8(tag)))?;
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let offset = u32::try_from(bytes.len()).map_err(|_| "offset overflow")?;
    let len = u32::try_from(data.len()).map_err(|_| "length overflow")?;
    bytes.extend_from_slice(data);
    bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    bytes[record + 12..record + 16].copy_from_slice(&len.to_be_bytes());
    Ok(())
}

fn check_harfbuzz(face_bytes: &'static [u8], tsv: &str) -> Result<(usize, usize), String> {
    let font = Font::parse_static(face_bytes).map_err(|e| e.to_string())?;
    let mut passed = 0usize;
    let mut failed = 0usize;
    for line in tsv.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<_> = line.split('\t').collect();
        if cols.len() != 5 {
            failed += 1;
            continue;
        }
        let dir = if cols[2] == "ltr" { Ltr } else { Rtl };
        let expected: Result<Vec<[i32; 7]>, _> = cols[4]
            .split(';')
            .map(|rec| -> Result<[i32; 7], String> {
                let nums: Result<Vec<i32>, _> = rec.split(',').map(str::parse::<i32>).collect();
                let nums = nums.map_err(|e| e.to_string())?;
                nums.try_into().map_err(|_| "bad record arity".to_owned())
            })
            .collect();
        let expected = expected?;
        let run = font
            .shape(
                cols[3],
                &ShapeOptions {
                    script: *b"arab",
                    direction: dir,
                    ..ShapeOptions::default()
                },
            )
            .map_err(|e| format!("{}: {e}", cols[0]))?;
        let observed: Vec<[i32; 7]> = run
            .glyphs
            .iter()
            .map(|g| {
                [
                    i32::from(g.glyph_id),
                    g.cluster.start as i32,
                    g.cluster.end as i32,
                    g.x_advance,
                    g.y_advance,
                    g.x_offset,
                    g.y_offset,
                ]
            })
            .collect();
        if run.logical_text() == cols[3] && run.direction == dir && observed == expected {
            passed += 1;
        } else {
            failed += 1;
        }
    }
    Ok((passed, failed))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // -----------------------------------------------------------------------
    // Stage G2 (UCR-12a): Bounded quadratic glyf + cubic CFF1 + negative ctrls
    // -----------------------------------------------------------------------
    let mut g2_pass = 0usize;
    let mut g2_fail = 0usize;

    let plex = Font::parse_static(PLEX_TTF)?;
    let o = plex.glyph_outline(plex.glyph_index('o'))?;
    let outer_area = o.contours.first().map_or(0.0, |c| c.signed_area());
    let inner_area = o.contours.get(1).map_or(0.0, |c| c.signed_area());
    let g2_quad_ok = plex.units_per_em == 1000
        && o.advance == 560
        && o.lsb == 47
        && o.contours.len() == 2
        && (outer_area + 202_875.541_666_666_7).abs() < 1e-7
        && (inner_area - 99_917.333_333_333_34).abs() < 1e-7;
    if g2_quad_ok {
        g2_pass += 1;
    } else {
        g2_fail += 1;
    }

    let cid = Font::parse_static(CID_F3_OTF)?;
    let cid_gid = cid.glyph_index('日');
    let cff = cid.cff_outline(cid_gid)?;
    let cff_areas = cff.contour_signed_areas()?;
    let cff_bbox = cid.cff_glyph_bbox(cid_gid)?;
    let g2_cubic_ok = cid.units_per_em == 1000
        && cff.advance == 600
        && cff.lsb == 0
        && cff_areas.len() == 1
        && (cff_areas[0] + 24_000.0).abs() < 1e-7
        && cff_bbox == Some([0, 0, 200, 150]);
    if g2_cubic_ok {
        g2_pass += 1;
    } else {
        g2_fail += 1;
    }

    // Negative control A: corrupt glyf duplicate contour ends [2, 2].
    let mut bad_ttf = FONT_SHELL_TTF.to_vec();
    let count = u16::from_be_bytes([bad_ttf[4], bad_ttf[5]]);
    let head_rec = (0..usize::from(count))
        .map(|i| 12 + i * 16)
        .find(|&at| bad_ttf.get(at..at + 4) == Some(b"head".as_slice()))
        .ok_or("missing head")?;
    let head = u32::from_be_bytes([
        bad_ttf[head_rec + 8],
        bad_ttf[head_rec + 9],
        bad_ttf[head_rec + 10],
        bad_ttf[head_rec + 11],
    ]) as usize;
    bad_ttf[head + 50..head + 52].copy_from_slice(&1u16.to_be_bytes());
    let mut bad_glyph = 2i16.to_be_bytes().to_vec();
    for coord in [0i16, 0, 200, 200] {
        bad_glyph.extend_from_slice(&coord.to_be_bytes());
    }
    bad_glyph.extend_from_slice(&2u16.to_be_bytes());
    bad_glyph.extend_from_slice(&2u16.to_be_bytes());
    bad_glyph.extend_from_slice(&0u16.to_be_bytes());
    bad_glyph.extend_from_slice(&[1, 1, 1]);
    for delta in [0i16, 100, 100, 0, 200, -200] {
        bad_glyph.extend_from_slice(&delta.to_be_bytes());
    }
    let mut loca = 0u32.to_be_bytes().to_vec();
    let end = u32::try_from(bad_glyph.len())?;
    for _ in 0..4 {
        loca.extend_from_slice(&end.to_be_bytes());
    }
    replace_sfnt_table(&mut bad_ttf, b"glyf", &bad_glyph)?;
    replace_sfnt_table(&mut bad_ttf, b"loca", &loca)?;
    let bad_glyf_rejected = Font::parse(bad_ttf)?.glyph_outline(0) == Err(OutlineError::Malformed);
    if bad_glyf_rejected {
        g2_pass += 1;
    } else {
        g2_fail += 1;
    }

    // Negative control B: corrupt CFF1 cubic charstring (rlineto before rmoveto).
    let mut bad_otf = CID_F3_OTF.to_vec();
    let program = [28, 0, 0, 28, 0, 0, 21, 28, 255, 150, 10, 14];
    let at = bad_otf
        .windows(program.len())
        .position(|w| w == program)
        .ok_or("missing glyph 3 program")?;
    bad_otf[at + 6] = 5;
    let bad_cff_rejected = matches!(
        Font::parse(bad_otf)?.cff_outline(3),
        Err(ref e) if e.kind == SubsetErrorKind::Malformed && e.table == *b"CFF " && e.glyph == Some(3)
    );
    if bad_cff_rejected {
        g2_pass += 1;
    } else {
        g2_fail += 1;
    }

    // -----------------------------------------------------------------------
    // Stage G3 (UCR-12b): Bounded latn + arab RTL shaping, bidi & selection
    // -----------------------------------------------------------------------
    let (naskh_pass, naskh_fail) = check_harfbuzz(NOTO_NASKH_TTF, NOTO_NASKH_TSV)?;
    let (kufi_pass, kufi_fail) = check_harfbuzz(NOTO_KUFI_TTF, NOTO_KUFI_TSV)?;

    let mut bidi_pass = 0usize;
    let mut bidi_fail = 0usize;
    for row in PARAGRAPH_TSV.lines().filter(|r| !r.starts_with('#')) {
        let f: Vec<_> = row.split('\t').collect();
        let text = f[1];
        let dir = if f[0] == "ltr" { Ltr } else { Rtl };
        let para = BidiParagraph::new(text, dir)?;
        let mut offsets: Vec<_> = text.char_indices().map(|(b, _)| b).collect();
        offsets.push(text.len());
        let start: usize = f[2].parse()?;
        let end: usize = f[3].parse()?;
        let mut levels = vec![b'?'; offsets.len() - 1];
        for span in para.logical_spans() {
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
        }
        let para_ok = levels == f[4].as_bytes();
        let mut order = Vec::new();
        for span in para.visual_spans(offsets[start]..offsets[end])? {
            levels[span.utf16_range.clone()].fill(b'0' + span.level);
            let mut idx: Vec<_> = span.utf16_range.collect();
            if span.level % 2 == 1 {
                idx.reverse();
            }
            order.extend(idx);
        }
        let expected: Result<Vec<usize>, _> = f[6].split(',').map(str::parse::<usize>).collect();
        if para_ok && &levels[start..end] == f[5].as_bytes() && order == expected? {
            bidi_pass += 1;
        } else {
            bidi_fail += 1;
        }
    }

    let shaping_font = Font::parse_static(SHAPING_TTF)?;
    let line = BidiLine::shape(
        &shaping_font,
        "aبَبb",
        Ltr,
        FontId::new(12),
        FontOrigin::BundledFace,
        10.0,
    )?;
    let sel_rects = line.selection_rects(0..3, 12.0, 13.0);
    let sel_ok = line.caret_at_byte(1, Leading).map(|c| c.visual_x) == Some(15.0)
        && line.caret_at_byte(1, Trailing).map(|c| c.visual_x) == Some(5.0)
        && sel_rects.len() == 2
        && (sel_rects[0].x, sel_rects[0].width) == (0.0, 5.0)
        && (sel_rects[1].x, sel_rects[1].width) == (10.0, 5.0);
    let g3_neg_ok = matches!(
        BidiLine::shape(
            &shaping_font,
            "بaZ",
            Rtl,
            FontId::new(12),
            FontOrigin::BundledFace,
            10.0,
        ),
        Err(LineError::Shape(ref e)) if e.kind == ShapeErrorKind::MissingGlyph && e.text_offset == Some(3)
    );
    let g3_pass = naskh_pass + kufi_pass + bidi_pass + usize::from(sel_ok) + usize::from(g3_neg_ok);
    let g3_fail =
        naskh_fail + kufi_fail + bidi_fail + usize::from(!sel_ok) + usize::from(!g3_neg_ok);

    // -----------------------------------------------------------------------
    // Stage G4 (deferred gap inventory): Unsupported scripts & controls
    // -----------------------------------------------------------------------
    let g4_deferred: &[(&str, char)] = &[
        ("hebr", 'א'),
        ("deva", 'ह'),
        ("hani", '中'),
        ("thai", 'ก'),
        ("hang", '한'),
        ("cyrl", 'Д'),
        ("grek", 'Ω'),
        ("bidi-rli", '\u{2067}'),
        ("bidi-rle", '\u{202b}'),
        ("zwj", '\u{200d}'),
        ("zwnj", '\u{200c}'),
        ("non-ascii-bracket", '〈'),
    ];
    let mut g4_rejected_cleanly = 0usize;
    let mut g4_unexpected = 0usize;
    let mut unsupported_labels = Vec::with_capacity(g4_deferred.len());
    for &(label, scalar) in g4_deferred {
        unsupported_labels.push(label);
        let text = format!("ب{scalar}a");
        if BidiLine::shape(
            &shaping_font,
            &text,
            Ltr,
            FontId::new(12),
            FontOrigin::BundledFace,
            10.0,
        ) == Err(LineError::Unsupported { byte: 2, scalar })
        {
            g4_rejected_cleanly += 1;
        } else {
            g4_unexpected += 1;
        }
    }

    println!("UCR-12 Staged Public-Interface Consumer Report (fmd-font)");
    println!("fixtures:");
    println!("  IBMPlexSans-Regular.ttf sha256={}", sha256_hex(PLEX_TTF));
    println!(
        "  FmdCidFormat3.otf       sha256={}",
        sha256_hex(CID_F3_OTF)
    );
    println!(
        "  NotoNaskhArabic-Reg.ttf sha256={}",
        sha256_hex(NOTO_NASKH_TTF)
    );
    println!(
        "  NotoKufiArabic-Reg.ttf  sha256={}",
        sha256_hex(NOTO_KUFI_TTF)
    );
    println!(
        "stage=G2 status={} passed={g2_pass} failed={g2_fail} unrun=0 (quad_outer={outer_area:.6} quad_inner={inner_area:.6} cubic_area={:.6} corrupt_glyf_rejected={bad_glyf_rejected} corrupt_cff_rejected={bad_cff_rejected})",
        if g2_fail == 0 { "PASS" } else { "FAIL" },
        cff_areas.first().copied().unwrap_or(0.0)
    );
    println!(
        "stage=G3 status={} passed={g3_pass} failed={g3_fail} unrun=0 (naskh={naskh_pass}/60 kufi={kufi_pass}/45 bidi_para={bidi_pass}/560 selection_roundtrip={sel_ok} missing_glyph_neg_ctrl={g3_neg_ok})",
        if g3_fail == 0 { "PASS" } else { "FAIL" }
    );
    println!(
        "stage=G4 status=OPEN_GAP_TRACKED negative_controls_passed={g4_rejected_cleanly} failed={g4_unexpected} unrun_shaping_scripts={} unsupported=[{}]",
        g4_deferred.len(),
        unsupported_labels.join(",")
    );

    if g2_fail > 0 || g3_fail > 0 || g4_unexpected > 0 {
        return Err("one or more UCR-12 checks failed".into());
    }
    Ok(())
}
