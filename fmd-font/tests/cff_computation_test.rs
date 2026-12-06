//! The original computation font and literal-outline companion are generated
//! independently and compared with FreeType before being committed. These
//! tests need no Python, FreeType, host fonts, or runtime font generation.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fmd_font::cff::Command;
use fmd_font::{EmbeddingFormat, Font};
use std::sync::Arc;

const COMPUTED: &[u8] = include_bytes!("../fonts/test-cff-computation/FmdComputed.otf");
const LITERAL: &[u8] = include_bytes!("../fonts/test-cff-computation/FmdLiteral.otf");
const LEFT_EDGES: [f64; 24] = [
    90.0, 100.0, 125.0, 1.75, 85.0, 100.0, 9.0, 1.0, 1.0, 1.0, 1.0, 70.0, 150.0, 70.0, 75.0, 90.0,
    -80.0, 140.0, 90.0, 40.0, 0.0, 30.0, 95.0, 200.0,
];

#[test]
fn computed_font_matches_independently_verified_literal_outlines() {
    let computed = Font::parse(COMPUTED.to_vec()).unwrap();
    let literal = Font::parse(LITERAL.to_vec()).unwrap();
    assert_eq!(computed.num_glyphs, 25);
    assert_eq!(
        computed.cff_outline(0).unwrap(),
        literal.cff_outline(0).unwrap()
    );
    for (i, x) in LEFT_EDGES.into_iter().enumerate() {
        let ch = char::from(b'A' + i as u8);
        let gid = computed.glyph_index(ch);
        assert_eq!(usize::from(gid), i + 1, "{ch}");
        let outline = computed.cff_outline(gid).unwrap();
        assert_eq!(outline, literal.cff_outline(gid).unwrap(), "{ch}");
        assert_eq!(outline.advance, 600, "{ch}");
        assert_eq!(outline.lsb, 0, "{ch}");
        assert!(
            matches!(outline.commands.first(), Some(Command::Move(p)) if p.x == x && p.y == 50.0)
        );
        assert_eq!(
            computed.cff_glyph_bbox(gid).unwrap(),
            Some([x.floor() as i16, 50, (x + 10.0).ceil() as i16, 70]),
            "{ch}"
        );
    }
}

#[test]
fn computed_fonts_subset_to_the_same_deterministic_font_as_literal_geometry() {
    let computed = Font::parse(COMPUTED.to_vec()).unwrap();
    let literal = Font::parse(LITERAL.to_vec()).unwrap();
    for chars in [
        ('A'..='X').collect::<Vec<_>>(),
        vec!['X', 'A', 'T', 'H', 'N', 'W'],
    ] {
        let subset = computed.try_subset(&chars).unwrap();
        let expected = literal.try_subset(&chars).unwrap();
        assert_eq!(subset.format, EmbeddingFormat::OpenTypeCff);
        assert_eq!(subset, expected);

        let mut reordered = chars.clone();
        reordered.reverse();
        reordered.push(chars[0]);
        assert_eq!(subset, computed.try_subset(&reordered).unwrap());

        let reparsed = Font::parse(subset.bytes).unwrap();
        for ch in chars {
            let old = computed.glyph_index(ch);
            let new = reparsed.glyph_index(ch);
            assert_ne!(new, 0, "{ch}");
            assert_eq!(new, subset.glyph_map[usize::from(old)]);
            assert_eq!(
                reparsed.cff_outline(new).unwrap(),
                computed.cff_outline(old).unwrap()
            );
        }
    }
}

#[test]
fn transient_storage_remains_per_glyph_during_concurrent_decoding() {
    let font = Arc::new(Font::parse(COMPUTED.to_vec()).unwrap());
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let font = Arc::clone(&font);
            std::thread::spawn(move || {
                for _ in 0..16 {
                    // W and X both write transient slot31, using distinct
                    // values. X also crosses local and global subroutines.
                    for (ch, x) in [('W', 95.0), ('X', 200.0)] {
                        let outline = font.cff_outline(font.glyph_index(ch)).unwrap();
                        assert!(
                            matches!(outline.commands.first(), Some(Command::Move(p)) if p.x == x && p.y == 50.0)
                        );
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
