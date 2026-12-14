//! Transient ordering of the already-admitted Arabic mark repertoire.
//!
//! Unicode 17 UAX #53, revision 11, specifies canonical mark ordering followed
//! by shadda and leading modifier-mark promotion. The properties below come
//! from Unicode 17 DerivedCombiningClass.txt and PropList.txt. This bounded
//! stage does not decompose/recompose scalars or change the original source.

use super::{Item, ShapeError, spend};

pub(super) const fn properties(scalar: char) -> (u8, bool) {
    let class = match scalar as u32 {
        0x064b..=0x0652 => (scalar as u32 - 0x064b + 27) as u8,
        0x0655..=0x0656 | 0x065c | 0x065f => 220,
        0x0653..=0x0654 | 0x0657..=0x065b | 0x065d..=0x065e => 230,
        0x0670 => 35,
        _ => 0,
    };
    (class, matches!(scalar, '\u{654}' | '\u{655}' | '\u{658}'))
}

fn promote(
    items: &mut [Item],
    class: u8,
    modifiers_only: bool,
    fuel: &mut usize,
) -> Result<(), ShapeError> {
    let mut start = 0;
    while start < items.len() {
        spend(fuel)?;
        if items[start].combining_class == class {
            break;
        }
        start += 1;
    }
    let mut end = start;
    while end < items.len() {
        spend(fuel)?;
        if items[end].combining_class != class
            || (modifiers_only && !items[end].modifier_combining_mark)
        {
            break;
        }
        end += 1;
    }
    if start != 0 && end != start {
        // Charge every moved item before the in-place stable rotation.
        for _ in 0..end {
            spend(fuel)?;
        }
        items[..end].rotate_right(end - start);
    }
    Ok(())
}

pub(super) fn reorder(items: &mut [Item], fuel: &mut usize) -> Result<(), ShapeError> {
    let mut start = 0;
    while start < items.len() {
        spend(fuel)?;
        if items[start].combining_class == 0 {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < items.len() && items[end].combining_class != 0 {
            spend(fuel)?;
            end += 1;
        }
        let sequence = &mut items[start..end];
        // Admission already bounds a consecutive mark sequence. Stable
        // insertion ordering charges comparisons/swaps to the shared budget.
        for index in 1..sequence.len() {
            let mut at = index;
            while at != 0 {
                spend(fuel)?;
                if sequence[at - 1].combining_class <= sequence[at].combining_class {
                    break;
                }
                sequence.swap(at - 1, at);
                at -= 1;
            }
        }
        promote(sequence, 33, false, fuel)?;
        promote(sequence, 230, true, fuel)?;
        promote(sequence, 220, true, fuel)?;
        start = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shaping::{ShapeErrorKind, ShapedGlyph};

    fn items(source: &str) -> Vec<Item> {
        source
            .char_indices()
            .map(|(at, scalar)| {
                let (combining_class, modifier_combining_mark) = properties(scalar);
                Item {
                    g: ShapedGlyph {
                        glyph_id: scalar as u16,
                        cluster: at..at + scalar.len_utf8(),
                        x_advance: 0,
                        y_advance: 0,
                        x_offset: 0,
                        y_offset: 0,
                    },
                    mark: combining_class != 0,
                    positioned: false,
                    form: *b"isol",
                    ligature_id: 0,
                    ligature_components: 0,
                    ligature_component: 0,
                    combining_class,
                    modifier_combining_mark,
                }
            })
            .collect()
    }

    #[test]
    fn unicode_mark_promotion_retains_each_original_source_span() {
        let mut input = items("ب\u{650}\u{64e}\u{651}\u{654}\u{655}\u{658}");
        let original: Vec<_> = input
            .iter()
            .map(|item| (item.g.cluster.clone(), item.g.glyph_id))
            .collect();
        assert!(reorder(&mut input, &mut 1000).is_ok());
        assert_eq!(
            input.iter().map(|item| item.g.glyph_id).collect::<Vec<_>>(),
            [0x628, 0x655, 0x654, 0x658, 0x651, 0x64e, 0x650]
        );
        let mut retained: Vec<_> = input
            .iter()
            .map(|item| (item.g.cluster.clone(), item.g.glyph_id))
            .collect();
        retained.sort_by_key(|(range, _)| range.start);
        assert_eq!(retained, original);
    }

    #[test]
    fn modifiers_after_same_class_nonmodifiers_are_not_promoted() {
        let mut input = items("ب\u{64e}\u{653}\u{654}\u{656}\u{655}\u{651}");
        assert!(reorder(&mut input, &mut 1000).is_ok());
        assert_eq!(
            input.iter().map(|item| item.g.glyph_id).collect::<Vec<_>>(),
            [0x628, 0x651, 0x64e, 0x656, 0x655, 0x653, 0x654]
        );
    }

    #[test]
    fn unclassified_scalars_are_barriers_and_work_is_bounded() {
        let mut input = items("ب\u{650}\u{301}\u{64e}\u{651}");
        assert!(reorder(&mut input, &mut 1000).is_ok());
        assert_eq!(
            input.iter().map(|item| item.g.glyph_id).collect::<Vec<_>>(),
            [0x628, 0x650, 0x301, 0x651, 0x64e]
        );
        let mut denied = items("ب\u{650}\u{64e}");
        assert!(matches!(
            reorder(&mut denied, &mut 0),
            Err(ShapeError {
                kind: ShapeErrorKind::BudgetExceeded,
                ..
            })
        ));
    }
}
