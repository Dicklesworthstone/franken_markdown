//! Bounded horizontal GPOS attachment, including the original component of
//! marks retained through GSUB ligatures. Glyph storage is in visual order;
//! lookup traversal and component indices follow logical writing order.

use super::*;

fn value(t: Table<'_>, p: usize, format: u16) -> Result<([i32; 4], usize), ShapeError> {
    if format & !15 != 0 {
        return Err(ShapeError {
            kind: ShapeErrorKind::UnsupportedLookup,
            ..t.bad(p)
        });
    }
    let mut values = [0; 4];
    let mut q = p;
    for (i, v) in values.iter_mut().enumerate() {
        if format & (1 << i) != 0 {
            *v = i32::from(t.i16(q)?);
            q += 2;
        }
    }
    Ok((values, q))
}

fn apply(g: &mut ShapedGlyph, v: [i32; 4]) -> Result<(), ShapeError> {
    for (dst, delta) in [
        (&mut g.x_offset, v[0]),
        (&mut g.y_offset, v[1]),
        (&mut g.x_advance, v[2]),
        (&mut g.y_advance, v[3]),
    ] {
        *dst = dst
            .checked_add(delta)
            .ok_or(error(ShapeErrorKind::BudgetExceeded))?;
    }
    Ok(())
}

fn previous(index: usize, len: usize, direction: Direction) -> Option<usize> {
    match direction {
        Direction::LeftToRight => index.checked_sub(1),
        Direction::RightToLeft => (index + 1 < len).then_some(index + 1),
    }
}

fn next(index: usize, len: usize, direction: Direction) -> Option<usize> {
    match direction {
        Direction::LeftToRight => (index + 1 < len).then_some(index + 1),
        Direction::RightToLeft => index.checked_sub(1),
    }
}

fn pair_candidate(
    items: &[Item],
    index: usize,
    direction: Direction,
    filter: &LookupFilter<'_>,
    fuel: &mut usize,
) -> Result<Option<usize>, ShapeError> {
    let mut cursor = next(index, items.len(), direction);
    while let Some(at) = cursor {
        spend(fuel)?;
        if !filter.ignores(&items[at])? {
            return Ok(Some(at));
        }
        cursor = next(at, items.len(), direction);
    }
    Ok(None)
}

fn attachment_candidate(
    items: &[Item],
    index: usize,
    direction: Direction,
    kind: u16,
    filter: &LookupFilter<'_>,
    fuel: &mut usize,
) -> Result<Option<usize>, ShapeError> {
    let mut cursor = previous(index, items.len(), direction);
    while let Some(at) = cursor {
        spend(fuel)?;
        let mark = filter.glyph_class(&items[at])? == 3;
        // Mark-to-mark may skip marks outside its filtering set, but it may
        // never borrow a mark from across the preceding base glyph.
        if kind == 6 && !mark {
            return Ok(None);
        }
        if !filter.ignores(&items[at])? && (kind == 6 || !mark) {
            return Ok(Some(at));
        }
        cursor = previous(at, items.len(), direction);
    }
    Ok(None)
}

fn same_mark_component(a: &Item, b: &Item) -> bool {
    a.ligature_id == b.ligature_id
        && (a.ligature_id == 0 || a.ligature_component == b.ligature_component)
}

fn attachment_anchor(
    t: Table<'_>,
    p: usize,
    kind: u16,
    coverage_index: usize,
    mark_class: (usize, usize),
    mark: &Item,
    base: &Item,
) -> Result<Option<(i32, i32)>, ShapeError> {
    let (class, classes) = mark_class;
    let array = t.offset(p, p + 10)?;
    if coverage_index >= usize::from(t.u16(array)?) {
        return Err(t.bad(array));
    }
    let (anchor_base, anchor_slot) = if kind == 5 {
        let attach = t.offset(array, array + 2 + coverage_index * 2)?;
        let count = usize::from(t.u16(attach)?);
        if count == 0 {
            return Err(t.bad(attach));
        }
        // GSUB preserves one-based component indices in logical order.
        // Unassociated marks attach to the final component. A font may expose
        // fewer virtual components than a nested substitution accumulated.
        let component = if mark.ligature_id != 0
            && mark.ligature_id == base.ligature_id
            && mark.ligature_component != 0
        {
            mark.ligature_component.min(count) - 1
        } else {
            count - 1
        };
        (attach, attach + 2 + (component * classes + class) * 2)
    } else {
        (array, array + 2 + (coverage_index * classes + class) * 2)
    };
    if t.u16(anchor_slot)? == 0 {
        return Ok(None);
    }
    Ok(Some(t.anchor(t.offset(anchor_base, anchor_slot)?)?))
}

fn attach(
    items: &mut [Item],
    mark: usize,
    base: usize,
    mark_anchor: (i32, i32),
    base_anchor: (i32, i32),
    fuel: &mut usize,
) -> Result<(), ShapeError> {
    let mut delta = 0i64;
    for item in &items[base.min(mark)..base.max(mark)] {
        spend(fuel)?;
        delta += i64::from(item.g.x_advance);
    }
    if base < mark {
        delta = -delta;
    }
    items[mark].g.x_offset = i32::try_from(
        delta + i64::from(items[base].g.x_offset) + i64::from(base_anchor.0)
            - i64::from(mark_anchor.0),
    )
    .map_err(|_| error(ShapeErrorKind::BudgetExceeded))?;
    items[mark].g.y_offset = i32::try_from(
        i64::from(items[base].g.y_offset) + i64::from(base_anchor.1) - i64::from(mark_anchor.1),
    )
    .map_err(|_| error(ShapeErrorKind::BudgetExceeded))?;
    items[mark].positioned = true;
    Ok(())
}

pub(super) fn position(
    t: Table<'_>,
    ids: &[u16],
    items: &mut [Item],
    direction: Direction,
    gdef: Option<Gdef<'_>>,
    fuel: &mut usize,
) -> Result<(), ShapeError> {
    for &id in ids {
        let lookup = lookup(t, id)?;
        let filter = LookupFilter::new(t, &lookup, gdef)?;
        for step in 0..items.len() {
            let i = if direction == Direction::RightToLeft {
                items.len() - 1 - step
            } else {
                step
            };
            spend(fuel)?;
            if filter.ignores(&items[i])? {
                continue;
            }
            for &sub in &lookup.subtables {
                let (kind, p) = extension(t, lookup.kind, sub)?;
                if !matches!(kind, 1 | 2 | 4 | 5 | 6) {
                    return Err(ShapeError {
                        kind: ShapeErrorKind::UnsupportedLookup,
                        ..t.bad(p)
                    });
                }
                let Some(ci) = t.coverage(t.offset(p, p + 2)?, items[i].g.glyph_id)? else {
                    continue;
                };
                if kind == 1 {
                    let format = t.u16(p + 4)?;
                    let q = match t.u16(p)? {
                        1 => p + 6,
                        2 => {
                            if ci >= usize::from(t.u16(p + 6)?) {
                                return Err(t.bad(p));
                            }
                            p + 8 + ci * format.count_ones() as usize * 2
                        }
                        _ => return Err(t.bad(p)),
                    };
                    let (v, _) = value(t, q, format)?;
                    apply(&mut items[i].g, v)?;
                    break;
                }
                if kind == 2 {
                    let pair_format = t.u16(p)?;
                    if !matches!(pair_format, 1 | 2) {
                        return Err(t.bad(p));
                    }
                    let Some(j) = pair_candidate(items, i, direction, &filter, fuel)? else {
                        continue;
                    };
                    let f1 = t.u16(p + 4)?;
                    let f2 = t.u16(p + 6)?;
                    if pair_format == 2 {
                        let a = t.class(t.offset(p, p + 8)?, items[i].g.glyph_id)?;
                        let b = t.class(t.offset(p, p + 10)?, items[j].g.glyph_id)?;
                        let n1 = usize::from(t.u16(p + 12)?);
                        let n2 = usize::from(t.u16(p + 14)?);
                        if n1.checked_mul(n2).is_none_or(|n| n > 1_000_000) {
                            return Err(error(ShapeErrorKind::BudgetExceeded));
                        }
                        if a >= n1 || b >= n2 {
                            return Err(t.bad(p));
                        }
                        let size = (f1.count_ones() + f2.count_ones()) as usize * 2;
                        let q = p + 16 + (a * n2 + b) * size;
                        let (v, next) = value(t, q, f1)?;
                        let (w, _) = value(t, next, f2)?;
                        apply(&mut items[i].g, v)?;
                        apply(&mut items[j].g, w)?;
                        break;
                    }
                    if ci >= usize::from(t.u16(p + 8)?) {
                        return Err(t.bad(p));
                    }
                    let set = t.offset(p, p + 10 + ci * 2)?;
                    let mut q = set + 2;
                    let mut found = false;
                    for _ in 0..t.u16(set)? {
                        spend(fuel)?;
                        let gid = t.u16(q)?;
                        let (a, next) = value(t, q + 2, f1)?;
                        let (b, next) = value(t, next, f2)?;
                        q = next;
                        if gid == items[j].g.glyph_id {
                            apply(&mut items[i].g, a)?;
                            apply(&mut items[j].g, b)?;
                            found = true;
                            break;
                        }
                    }
                    if found {
                        break;
                    }
                    continue;
                }
                if t.u16(p)? != 1 || filter.glyph_class(&items[i])? != 3 {
                    return Err(t.bad(p));
                }
                let Some(j) = attachment_candidate(items, i, direction, kind, &filter, fuel)?
                else {
                    continue;
                };
                if kind == 6 && !same_mark_component(&items[i], &items[j]) {
                    continue;
                }
                let Some(bi) = t.coverage(t.offset(p, p + 4)?, items[j].g.glyph_id)? else {
                    continue;
                };
                let classes = usize::from(t.u16(p + 6)?);
                if classes > 256 {
                    return Err(error(ShapeErrorKind::BudgetExceeded));
                }
                if classes == 0 {
                    return Err(t.bad(p + 6));
                }
                let marks = t.offset(p, p + 8)?;
                if ci >= usize::from(t.u16(marks)?) {
                    return Err(t.bad(marks));
                }
                let class = usize::from(t.u16(marks + 2 + ci * 4)?);
                if class >= classes {
                    return Err(t.bad(marks));
                }
                let ma = t.anchor(t.offset(marks, marks + 4 + ci * 4)?)?;
                let Some(ba) =
                    attachment_anchor(t, p, kind, bi, (class, classes), &items[i], &items[j])?
                else {
                    continue;
                };
                attach(items, i, j, ma, ba, fuel)?;
                break;
            }
        }
    }
    Ok(())
}
