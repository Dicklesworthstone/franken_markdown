//! Detect strong right-to-left scalars before selecting a PDF text path.
//!
//! This is admission detection, not a Unicode bidi implementation. Keeping
//! assigned exceptions out of the table preserves the existing Latin path.
//!
//! Generated from Unicode 17.0.0 `DerivedBidiClass.txt`, applying all `@missing`
//! defaults before explicit assignments and retaining only `R` and `AL`.
//! Source: <https://www.unicode.org/Public/17.0.0/ucd/extracted/DerivedBidiClass.txt>
//! SHA-256: 4867b4b7f0731ed1bfcd34cc6251211ff1542541fce0734b6fbda139ee80b3a4
//! Unicode data copyright 2025 Unicode, Inc.; <https://www.unicode.org/license.txt>.

pub(super) fn is_rtl(scalar: char) -> bool {
    let code = u32::from(scalar);
    let index = RTL_RANGES.partition_point(|&(_, end)| end < code);
    RTL_RANGES
        .get(index)
        .is_some_and(|&(start, _)| start <= code)
}

const RTL_RANGES: &[(u32, u32)] = &[
    (0x0590, 0x0590),
    (0x05BE, 0x05BE),
    (0x05C0, 0x05C0),
    (0x05C3, 0x05C3),
    (0x05C6, 0x05C6),
    (0x05C8, 0x05FF),
    (0x0608, 0x0608),
    (0x060B, 0x060B),
    (0x060D, 0x060D),
    (0x061B, 0x064A),
    (0x066D, 0x066F),
    (0x0671, 0x06D5),
    (0x06E5, 0x06E6),
    (0x06EE, 0x06EF),
    (0x06FA, 0x0710),
    (0x0712, 0x072F),
    (0x074B, 0x07A5),
    (0x07B1, 0x07EA),
    (0x07F4, 0x07F5),
    (0x07FA, 0x07FC),
    (0x07FE, 0x0815),
    (0x081A, 0x081A),
    (0x0824, 0x0824),
    (0x0828, 0x0828),
    (0x082E, 0x0858),
    (0x085C, 0x088F),
    (0x0892, 0x0896),
    (0x08A0, 0x08C9),
    (0x200F, 0x200F),
    (0xFB1D, 0xFB1D),
    (0xFB1F, 0xFB28),
    (0xFB2A, 0xFBC2),
    (0xFBD3, 0xFD3D),
    (0xFD50, 0xFD8F),
    (0xFD92, 0xFDC7),
    (0xFDF0, 0xFDFC),
    (0xFE70, 0xFEFE),
    (0x10800, 0x1091E),
    (0x10920, 0x10A00),
    (0x10A04, 0x10A04),
    (0x10A07, 0x10A0B),
    (0x10A10, 0x10A37),
    (0x10A3B, 0x10A3E),
    (0x10A40, 0x10AE4),
    (0x10AE7, 0x10B38),
    (0x10B40, 0x10D23),
    (0x10D28, 0x10D2F),
    (0x10D3A, 0x10D3F),
    (0x10D4A, 0x10D68),
    (0x10D6F, 0x10E5F),
    (0x10E7F, 0x10EAA),
    (0x10EAD, 0x10ECF),
    (0x10ED9, 0x10EF9),
    (0x10F00, 0x10F45),
    (0x10F51, 0x10F81),
    (0x10F86, 0x10FFF),
    (0x1E800, 0x1E8CF),
    (0x1E8D7, 0x1E943),
    (0x1E94B, 0x1EEEF),
    (0x1EEF2, 0x1EFFF),
];

#[cfg(test)]
mod tests {
    use super::is_rtl;

    #[test]
    fn presentation_and_supplementary_letters_require_directional_admission() {
        for scalar in [
            '\u{05d0}',
            '\u{0628}',
            '\u{fb4f}',
            '\u{fe8f}',
            '\u{10d50}',
            '\u{1e900}',
            '\u{1ee00}',
        ] {
            assert!(is_rtl(scalar), "U+{:04X}", u32::from(scalar));
        }
    }

    #[test]
    fn assigned_exceptions_do_not_inherit_the_surrounding_rtl_default() {
        for scalar in [
            'a',
            '\u{03b1}',
            '\u{0410}',
            '\u{4e2d}',
            '\u{fb01}',
            '\u{fb1e}',
            '\u{fd3e}',
            '\u{feff}',
            '\u{1091f}',
            '\u{10d30}',
            '\u{10d40}',
            '\u{10d69}',
            '\u{1eef0}',
        ] {
            assert!(!is_rtl(scalar), "U+{:04X}", u32::from(scalar));
        }
    }

    #[test]
    fn reserved_rtl_scalars_keep_the_published_unicode_defaults() {
        for scalar in ['\u{0590}', '\u{10d3a}', '\u{1ef00}'] {
            assert!(is_rtl(scalar), "U+{:04X}", u32::from(scalar));
        }
    }
}
