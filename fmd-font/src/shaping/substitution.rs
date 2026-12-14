//! Bounded GSUB in logical writing order. Context records address the live
//! input sequence after preceding substitutions, as required by OpenType's
//! GSUB and Common Table Formats chapters. Each nested lookup owns its flags.

use super::*;

const MAX_GLYPHS: usize = 4096;
const MAX_NESTING: usize = 16;

fn charge(fuel: &mut usize, work: usize) -> Result<(), ShapeError> {
    *fuel = fuel
        .checked_sub(work)
        .ok_or(error(ShapeErrorKind::BudgetExceeded))?;
    Ok(())
}

#[derive(Clone, Copy)]
struct CoverageList {
    at: usize,
    count: usize,
}

impl CoverageList {
    fn read(t: Table<'_>, cursor: &mut usize) -> Result<Self, ShapeError> {
        let count = usize::from(t.u16(*cursor)?);
        if count > MAX_GLYPHS {
            return Err(error(ShapeErrorKind::BudgetExceeded));
        }
        let at = *cursor + 2;
        let end = at + count * 2;
        t.d.get(at..end).ok_or(t.bad(at))?;
        *cursor = end;
        Ok(Self { at, count })
    }

    fn contains(
        self,
        t: Table<'_>,
        base: usize,
        index: usize,
        glyph: u16,
    ) -> Result<bool, ShapeError> {
        let coverage = t.offset(base, self.at + index * 2)?;
        Ok(t.coverage(coverage, glyph)?.is_some())
    }
}

struct Context {
    // Entries excluded by the parent's lookup flags are absent. Expansions
    // add live sequence positions; contractions remove consumed positions.
    positions: Vec<usize>,
    end: usize,
}

struct Engine<'font, 'run> {
    table: Table<'font>,
    gdef: Option<Gdef<'font>>,
    items: &'run mut Vec<Item>,
    next_ligature_id: &'run mut usize,
    fuel: &'run mut usize,
    contexts: Vec<Context>,
}

impl Engine<'_, '_> {
    fn next(
        &mut self,
        start: usize,
        filter: &LookupFilter<'_>,
    ) -> Result<Option<usize>, ShapeError> {
        for at in start..self.items.len() {
            spend(self.fuel)?;
            if !filter.ignores(&self.items[at])? {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    fn previous(
        &mut self,
        start: usize,
        filter: &LookupFilter<'_>,
    ) -> Result<Option<usize>, ShapeError> {
        for at in (0..start).rev() {
            spend(self.fuel)?;
            if !filter.ignores(&self.items[at])? {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    fn classify(&mut self, at: usize, filter: &LookupFilter<'_>) -> Result<(), ShapeError> {
        let class = filter.glyph_class(&self.items[at])?;
        if class != 0 {
            self.items[at].mark = class == 3;
        }
        Ok(())
    }

    fn expanded(&mut self, at: usize, count: usize) -> Result<(), ShapeError> {
        let added = count - 1;
        if added == 0 {
            return Ok(());
        }
        for context in &mut self.contexts {
            charge(self.fuel, context.positions.len())?;
            let position = context.positions.binary_search(&at).ok();
            for index in &mut context.positions {
                if *index > at {
                    *index += added;
                }
            }
            if let Some(position) = position {
                charge(self.fuel, context.positions.len() - position + count)?;
                drop(
                    context
                        .positions
                        .splice(position..position + 1, at..at + count),
                );
            }
            if at < context.end {
                context.end += added;
            }
        }
        Ok(())
    }

    fn contracted(&mut self, indices: &[usize]) -> Result<(), ShapeError> {
        let removed = &indices[1..];
        for context in &mut self.contexts {
            charge(self.fuel, context.positions.len() + removed.len())?;
            let mut deleted = 0;
            let mut kept = 0;
            for read in 0..context.positions.len() {
                let old = context.positions[read];
                while deleted < removed.len() && removed[deleted] < old {
                    deleted += 1;
                }
                if removed.get(deleted) != Some(&old) {
                    context.positions[kept] = old - deleted;
                    kept += 1;
                }
            }
            context.positions.truncate(kept);
            context.end -= removed.partition_point(|&index| index < context.end);
        }
        Ok(())
    }

    fn multiple(
        &mut self,
        p: usize,
        ci: usize,
        at: usize,
        filter: &LookupFilter<'_>,
    ) -> Result<usize, ShapeError> {
        let t = self.table;
        if t.u16(p)? != 1 || ci >= usize::from(t.u16(p + 4)?) {
            return Err(t.bad(p));
        }
        let sequence = t.offset(p, p + 6 + ci * 2)?;
        let count = usize::from(t.u16(sequence)?);
        // OpenType forbids using MultipleSubst as glyph deletion.
        if count == 0 {
            return Err(t.bad(sequence));
        }
        if self.items.len() - 1 + count > MAX_GLYPHS {
            return Err(error(ShapeErrorKind::BudgetExceeded));
        }
        charge(self.fuel, self.items.len() - at + count)?;
        let original = self.items[at].clone();
        let mut replacements = Vec::with_capacity(count);
        for index in 0..count {
            let mut item = original.clone();
            item.g.glyph_id = t.u16(sequence + 2 + index * 2)?;
            if count != 1 {
                // Each output is a separate glyph. Keep mark ownership and
                // original source coordinates, without counting the former
                // ligature's components again for every expanded glyph.
                item.ligature_components = 0;
            }
            let class = filter.glyph_class(&item)?;
            if class != 0 {
                item.mark = class == 3;
            }
            replacements.push(item);
        }
        drop(self.items.splice(at..at + 1, replacements));
        self.expanded(at, count)?;
        Ok(at + count)
    }

    fn ligature(
        &mut self,
        p: usize,
        ci: usize,
        at: usize,
        filter: &LookupFilter<'_>,
    ) -> Result<Option<usize>, ShapeError> {
        let t = self.table;
        if t.u16(p)? != 1 || ci >= usize::from(t.u16(p + 4)?) {
            return Err(t.bad(p));
        }
        let set = t.offset(p, p + 6 + ci * 2)?;
        for entry in 0..usize::from(t.u16(set)?) {
            spend(self.fuel)?;
            let lig = t.offset(set, set + 2 + entry * 2)?;
            let count = usize::from(t.u16(lig + 2)?);
            if count < 2 {
                return Err(t.bad(lig));
            }
            if count > MAX_GLYPHS {
                return Err(error(ShapeErrorKind::BudgetExceeded));
            }
            let mut indices = vec![at];
            let mut cursor = at + 1;
            for component in 1..count {
                let Some(next) = self.next(cursor, filter)? else {
                    break;
                };
                if self.items[next].g.glyph_id != t.u16(lig + 2 + component * 2)? {
                    break;
                }
                indices.push(next);
                cursor = next + 1;
            }
            if indices.len() == count {
                // Vec removal shifts a tail for each consumed component.
                // Charge these copies as well as ligate's ownership work.
                for (removed, &index) in indices[1..].iter().rev().enumerate() {
                    charge(self.fuel, self.items.len() - removed - index - 1)?;
                }
                ligate(
                    self.items,
                    &indices,
                    t.u16(lig)?,
                    self.next_ligature_id,
                    self.fuel,
                )?;
                self.contracted(&indices)?;
                self.classify(at, filter)?;
                return Ok(Some(at + 1));
            }
        }
        Ok(None)
    }

    fn chained(
        &mut self,
        p: usize,
        at: usize,
        filter: &LookupFilter<'_>,
        depth: usize,
    ) -> Result<Option<usize>, ShapeError> {
        let t = self.table;
        match t.u16(p)? {
            3 => {}
            1 | 2 => {
                return Err(ShapeError {
                    kind: ShapeErrorKind::UnsupportedLookup,
                    ..t.bad(p)
                });
            }
            _ => return Err(t.bad(p)),
        }
        let mut cursor = p + 2;
        let backtrack = CoverageList::read(t, &mut cursor)?;
        let input = CoverageList::read(t, &mut cursor)?;
        if input.count == 0 {
            return Err(t.bad(input.at - 2));
        }
        let lookahead = CoverageList::read(t, &mut cursor)?;
        let records = usize::from(t.u16(cursor)?);
        let records_at = cursor + 2;
        t.d.get(records_at..records_at + records * 4)
            .ok_or(t.bad(records_at))?;
        if !input.contains(t, p, 0, self.items[at].g.glyph_id)? {
            return Ok(None);
        }
        let mut positions = vec![at];
        cursor = at + 1;
        for component in 1..input.count {
            let Some(next) = self.next(cursor, filter)? else {
                return Ok(None);
            };
            if !input.contains(t, p, component, self.items[next].g.glyph_id)? {
                return Ok(None);
            }
            positions.push(next);
            cursor = next + 1;
        }
        let end = cursor;
        for component in 0..lookahead.count {
            let Some(next) = self.next(cursor, filter)? else {
                return Ok(None);
            };
            if !lookahead.contains(t, p, component, self.items[next].g.glyph_id)? {
                return Ok(None);
            }
            cursor = next + 1;
        }
        cursor = at;
        for component in 0..backtrack.count {
            let Some(previous) = self.previous(cursor, filter)? else {
                return Ok(None);
            };
            if !backtrack.contains(t, p, component, self.items[previous].g.glyph_id)? {
                return Ok(None);
            }
            cursor = previous;
        }
        let context_index = self.contexts.len();
        self.contexts.push(Context { positions, end });
        for record in 0..records {
            spend(self.fuel)?;
            let r = records_at + record * 4;
            let sequence_index = usize::from(t.u16(r)?);
            let target = *self.contexts[context_index]
                .positions
                .get(sequence_index)
                .ok_or(t.bad(r))?;
            let nested_id = t.u16(r + 2)?;
            let nested = lookup(t, nested_id)?;
            // No feature mask or parent filtering is inherited. The selected
            // nested lookup matches at precisely this current sequence index.
            self.apply(&nested, target, depth + 1)?;
        }
        let context = self.contexts.pop().ok_or(t.bad(p))?;
        // A matched context with zero actions still blocks later subtables
        // and skips its complete input. Its lookahead remains available.
        Ok(Some(context.end))
    }

    fn apply(
        &mut self,
        data: &Lookup,
        at: usize,
        depth: usize,
    ) -> Result<Option<usize>, ShapeError> {
        spend(self.fuel)?;
        if depth >= MAX_NESTING {
            return Err(error(ShapeErrorKind::BudgetExceeded));
        }
        let t = self.table;
        let filter = LookupFilter::new(t, data, self.gdef)?;
        // Top-level iteration filters candidate glyphs. A contextual record
        // has already selected its exact current target; nested flags apply
        // only when matching the other glyphs of that nested lookup.
        if depth == 0 && filter.ignores(&self.items[at])? {
            return Ok(None);
        }
        for &sub in &data.subtables {
            let (kind, p) = extension(t, data.kind, sub)?;
            if kind == 6 {
                if let Some(next) = self.chained(p, at, &filter, depth)? {
                    return Ok(Some(next));
                }
                continue;
            }
            if !matches!(kind, 1 | 2 | 4) {
                return Err(ShapeError {
                    kind: ShapeErrorKind::UnsupportedLookup,
                    ..t.bad(p)
                });
            }
            let Some(ci) = t.coverage(t.offset(p, p + 2)?, self.items[at].g.glyph_id)? else {
                continue;
            };
            match kind {
                1 => {
                    let glyph_id = match t.u16(p)? {
                        1 => self.items[at].g.glyph_id.wrapping_add(t.u16(p + 4)?),
                        2 => {
                            if ci >= usize::from(t.u16(p + 4)?) {
                                return Err(t.bad(p));
                            }
                            t.u16(p + 6 + ci * 2)?
                        }
                        _ => return Err(t.bad(p)),
                    };
                    self.items[at].g.glyph_id = glyph_id;
                    self.classify(at, &filter)?;
                    return Ok(Some(at + 1));
                }
                2 => return self.multiple(p, ci, at, &filter).map(Some),
                4 => {
                    if let Some(next) = self.ligature(p, ci, at, &filter)? {
                        return Ok(Some(next));
                    }
                }
                _ => return Err(t.bad(p)),
            }
        }
        Ok(None)
    }
}

pub(super) fn substitute(
    t: Table<'_>,
    ids: &[u16],
    items: &mut Vec<Item>,
    form: Option<[u8; 4]>,
    gdef: Option<Gdef<'_>>,
    next_ligature_id: &mut usize,
    fuel: &mut usize,
) -> Result<(), ShapeError> {
    if items.len() > MAX_GLYPHS {
        return Err(error(ShapeErrorKind::BudgetExceeded));
    }
    let mut engine = Engine {
        table: t,
        gdef,
        items,
        next_ligature_id,
        fuel,
        contexts: Vec::new(),
    };
    for &id in ids {
        let data = lookup(t, id)?;
        let mut at = 0;
        while at < engine.items.len() {
            spend(engine.fuel)?;
            if form.is_some_and(|form| engine.items[at].form != form) {
                at += 1;
                continue;
            }
            at = engine.apply(&data, at, 0)?.unwrap_or(at + 1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(values: &[u16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }

    fn append(out: &mut Vec<u8>, slot: usize, bytes: Vec<u8>) {
        let offset = out.len() as u16;
        out[slot..slot + 2].copy_from_slice(&offset.to_be_bytes());
        out.extend(bytes);
    }

    fn single(from: u16, to: u16) -> Vec<u8> {
        words(&[2, 8, 1, to, 1, 1, from])
    }

    fn multiple(from: u16, to: &[u16]) -> Vec<u8> {
        let mut out = words(&[1, 0, 1, 0]);
        let mut sequence = words(&[to.len() as u16]);
        sequence.extend(words(to));
        append(&mut out, 6, sequence);
        append(&mut out, 2, words(&[1, 1, from]));
        out
    }

    fn ligature(from: &[u16], to: u16) -> Vec<u8> {
        let mut out = words(&[1, 0, 1, 8, 1, 4, to, from.len() as u16]);
        out.extend(words(&from[1..]));
        append(&mut out, 2, words(&[1, 1, from[0]]));
        out
    }

    fn chain(input: &[u16], back: &[u16], ahead: &[u16], records: &[(u16, u16)]) -> Vec<u8> {
        let mut out = words(&[3]);
        let mut coverages = Vec::new();
        for sequence in [back, input, ahead] {
            out.extend(words(&[sequence.len() as u16]));
            for &glyph in sequence {
                coverages.push((out.len(), glyph));
                out.extend([0, 0]);
            }
        }
        out.extend(words(&[records.len() as u16]));
        for &(position, lookup) in records {
            out.extend(words(&[position, lookup]));
        }
        for (slot, glyph) in coverages {
            append(&mut out, slot, words(&[1, 1, glyph]));
        }
        out
    }

    type TestLookup = (u16, u16, Vec<Vec<u8>>);

    fn gsub(lookups: Vec<TestLookup>) -> Vec<u8> {
        let mut list = words(&[lookups.len() as u16]);
        list.resize(2 + lookups.len() * 2, 0);
        for (index, (kind, flags, subtables)) in lookups.into_iter().enumerate() {
            let mut lookup = words(&[kind, flags, subtables.len() as u16]);
            lookup.resize(6 + subtables.len() * 2, 0);
            for (subindex, subtable) in subtables.into_iter().enumerate() {
                append(&mut lookup, 6 + subindex * 2, subtable);
            }
            append(&mut list, 2 + index * 2, lookup);
        }
        let mut out = words(&[1, 0, 0, 0, 10]);
        out.extend(list);
        out
    }

    fn execute(
        lookups: Vec<TestLookup>,
        selected: &[u16],
        glyphs: &[u16],
    ) -> Result<Vec<Item>, ShapeError> {
        let data = gsub(lookups);
        let reads = std::cell::Cell::new(2_000_000);
        let table = Table {
            d: &data,
            tag: *b"GSUB",
            fuel: &reads,
        };
        let mut items: Vec<_> = glyphs
            .iter()
            .enumerate()
            .map(|(index, &glyph)| Item {
                g: ShapedGlyph {
                    glyph_id: glyph,
                    cluster: index..index + 1,
                    x_advance: 0,
                    y_advance: 0,
                    x_offset: 0,
                    y_offset: 0,
                },
                mark: glyph == 99,
                positioned: false,
                form: *b"isol",
                ligature_id: 0,
                ligature_components: 0,
                ligature_component: 0,
                combining_class: 0,
                modifier_combining_mark: false,
            })
            .collect();
        substitute(
            table,
            selected,
            &mut items,
            None,
            None,
            &mut 1,
            &mut 1_000_000,
        )?;
        Ok(items)
    }

    fn glyphs(items: &[Item]) -> Vec<u16> {
        items.iter().map(|item| item.g.glyph_id).collect()
    }

    #[test]
    fn multiple_preserves_source_and_does_not_reprocess_inserted_outputs() -> Result<(), ShapeError>
    {
        let result = execute(vec![(2, 0, vec![multiple(10, &[10, 11])])], &[0], &[10, 10])?;
        assert_eq!(glyphs(&result), [10, 11, 10, 11]);
        assert_eq!(
            result
                .iter()
                .map(|item| item.g.cluster.clone())
                .collect::<Vec<_>>(),
            [0..1, 0..1, 1..2, 1..2]
        );
        Ok(())
    }

    #[test]
    fn context_records_index_the_expanded_input() -> Result<(), ShapeError> {
        let result = execute(
            vec![
                (6, 0, vec![chain(&[10, 20], &[], &[], &[(0, 1), (2, 2)])]),
                (2, 0, vec![multiple(10, &[11, 12])]),
                (1, 0, vec![single(20, 21)]),
            ],
            &[0],
            &[10, 20],
        )?;
        assert_eq!(glyphs(&result), [11, 12, 21]);
        Ok(())
    }

    #[test]
    fn partial_ligation_merges_the_retained_left_expansion_sibling() -> Result<(), ShapeError> {
        // Independent HB: "ab", a -> x,y then y+b -> z, produces x,z
        // with both glyphs at source cluster0, spanning the complete "ab".
        let result = execute(
            vec![
                (2, 0, vec![multiple(10, &[11, 12])]),
                (4, 0, vec![ligature(&[12, 20], 30)]),
            ],
            &[0, 1],
            &[10, 20],
        )?;
        assert_eq!(glyphs(&result), [11, 30]);
        assert!(result.iter().all(|item| item.g.cluster == (0..2)));
        Ok(())
    }

    #[test]
    fn partial_ligation_merges_expansion_siblings_on_both_sides() -> Result<(), ShapeError> {
        // Independent HB: a -> x,y; b -> v,w; y+v -> z leaves x,z,w,
        // all at source cluster0. Neither surviving sibling may keep a
        // narrower source range overlapping the newly merged ligature.
        let result = execute(
            vec![
                (2, 0, vec![multiple(10, &[11, 12])]),
                (2, 0, vec![multiple(20, &[21, 22])]),
                (4, 0, vec![ligature(&[12, 21], 30)]),
            ],
            &[0, 1, 2],
            &[10, 20],
        )?;
        assert_eq!(glyphs(&result), [11, 30, 22]);
        assert!(result.iter().all(|item| item.g.cluster == (0..2)));
        Ok(())
    }

    #[test]
    fn context_records_index_the_contracted_input() -> Result<(), ShapeError> {
        // The OpenType example: middle two of four glyphs ligate; the final
        // original glyph is now sequence position 2, rather than position 3.
        let result = execute(
            vec![
                (
                    6,
                    0,
                    vec![chain(&[10, 20, 30, 40], &[], &[], &[(1, 1), (2, 2)])],
                ),
                (4, 0, vec![ligature(&[20, 30], 25)]),
                (1, 0, vec![single(40, 41)]),
            ],
            &[0],
            &[10, 20, 30, 40],
        )?;
        assert_eq!(glyphs(&result), [10, 25, 41]);
        assert_eq!(result[1].g.cluster, 1..3);
        Ok(())
    }

    #[test]
    fn deeply_nested_expansion_updates_every_active_context() -> Result<(), ShapeError> {
        let result = execute(
            vec![
                (6, 0, vec![chain(&[10, 20], &[], &[], &[(0, 1), (2, 3)])]),
                (6, 0, vec![chain(&[10], &[], &[], &[(0, 2)])]),
                (2, 0, vec![multiple(10, &[11, 12])]),
                (1, 0, vec![single(20, 21)]),
            ],
            &[0],
            &[10, 20],
        )?;
        assert_eq!(glyphs(&result), [11, 12, 21]);
        Ok(())
    }

    #[test]
    fn nested_lookup_filters_are_independent_of_context_filters() -> Result<(), ShapeError> {
        for (flags, expected) in [(0, vec![10, 99, 20]), (8, vec![15, 99])] {
            let result = execute(
                vec![
                    (6, 8, vec![chain(&[10, 20], &[], &[], &[(0, 1)])]),
                    (4, flags, vec![ligature(&[10, 20], 15)]),
                ],
                &[0],
                &[10, 99, 20],
            )?;
            assert_eq!(glyphs(&result), expected);
            if flags == 8 {
                assert_eq!(result[0].ligature_components, 2);
                assert_eq!(result[1].ligature_id, result[0].ligature_id);
                assert_eq!(result[1].ligature_component, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn nested_target_is_selected_even_when_its_class_is_ignored() -> Result<(), ShapeError> {
        // Independently observed with Naskh's nested rlig singles 2/3 and
        // top-level joining singles 11/12/13, all set to IgnoreBaseGlyphs.
        let direct = execute(vec![(1, 2, vec![single(10, 11)])], &[0], &[10])?;
        assert_eq!(glyphs(&direct), [10]);
        let nested = execute(
            vec![
                (6, 0, vec![chain(&[10], &[], &[], &[(0, 1)])]),
                (1, 2, vec![single(10, 11)]),
            ],
            &[0],
            &[10],
        )?;
        assert_eq!(glyphs(&nested), [11]);
        Ok(())
    }

    #[test]
    fn consumed_marks_count_in_mixed_ligatures_but_composition_keeps_base_identity()
    -> Result<(), ShapeError> {
        let mut original = execute(Vec::new(), &[], &[10, 98, 99, 20])?;
        original[1].mark = true;
        for item in &mut original[..3] {
            item.g.cluster = 0..3;
        }
        // Independent HarfBuzz probe: a + acute + grave + b. A mixed
        // a/acute/b ligature skips grave. With advance500 and anchors100,
        // 200,300, retained grave uses component2 (x=-300).
        let mut mixed = original.clone();
        ligate(&mut mixed, &[0, 1, 3], 15, &mut 1, &mut 1000)?;
        assert_eq!(glyphs(&mixed), [15, 99]);
        assert_eq!(mixed[0].ligature_components, 3);
        assert_eq!(mixed[1].ligature_id, mixed[0].ligature_id);
        assert_eq!(mixed[1].ligature_component, 2);

        // Composing a+acute into one base first, then ligating that base
        // with b, instead retains grave on component1 (HB x=-400).
        let mut composed = original;
        let mut identity = 1;
        let mut fuel = 1000;
        ligate(&mut composed, &[0, 1], 11, &mut identity, &mut fuel)?;
        assert_eq!(composed[0].ligature_components, 0);
        ligate(&mut composed, &[0, 2], 15, &mut identity, &mut fuel)?;
        assert_eq!(glyphs(&composed), [15, 99]);
        assert_eq!(composed[0].ligature_components, 2);
        assert_eq!(composed[1].ligature_id, composed[0].ligature_id);
        assert_eq!(composed[1].ligature_component, 1);
        Ok(())
    }

    #[test]
    fn backtrack_is_reversed_and_lookahead_is_not_consumed() -> Result<(), ShapeError> {
        let result = execute(
            vec![
                (6, 8, vec![chain(&[30], &[20, 10], &[40], &[(0, 1)])]),
                (1, 0, vec![single(30, 31)]),
            ],
            &[0],
            &[10, 99, 20, 30, 99, 40],
        )?;
        assert_eq!(glyphs(&result), [10, 99, 20, 31, 99, 40]);
        let repeated = execute(
            vec![
                (6, 0, vec![chain(&[10, 10], &[], &[10], &[(0, 1)])]),
                (1, 0, vec![single(10, 11)]),
            ],
            &[0],
            &[10, 10, 10, 10, 10],
        )?;
        assert_eq!(glyphs(&repeated), [11, 10, 11, 10, 10]);
        Ok(())
    }

    #[test]
    fn zero_action_context_blocks_later_subtables_and_skips_its_input() -> Result<(), ShapeError> {
        let result = execute(
            vec![
                (
                    6,
                    0,
                    vec![
                        chain(&[10, 10], &[], &[], &[]),
                        chain(&[10], &[], &[], &[(0, 1)]),
                    ],
                ),
                (1, 0, vec![single(10, 11)]),
            ],
            &[0],
            &[10, 10, 10],
        )?;
        assert_eq!(glyphs(&result), [10, 10, 11]);
        Ok(())
    }

    #[test]
    fn recursive_context_and_expansion_growth_have_hard_ceilings() {
        let recursive = execute(
            vec![(6, 0, vec![chain(&[10], &[], &[], &[(0, 0)])])],
            &[0],
            &[10],
        );
        assert!(matches!(
            recursive,
            Err(ShapeError {
                kind: ShapeErrorKind::BudgetExceeded,
                ..
            })
        ));
        let too_large = execute(
            vec![(2, 0, vec![multiple(10, &[10, 11])])],
            &[0],
            &vec![10; MAX_GLYPHS],
        );
        assert!(matches!(
            too_large,
            Err(ShapeError {
                kind: ShapeErrorKind::BudgetExceeded,
                ..
            })
        ));
    }

    #[test]
    fn malformed_actions_and_selected_unsupported_lookups_are_typed() -> Result<(), ShapeError> {
        let deletion = execute(vec![(2, 0, vec![multiple(10, &[])])], &[0], &[10]);
        assert!(matches!(
            deletion,
            Err(ShapeError {
                kind: ShapeErrorKind::MalformedFont,
                ..
            })
        ));
        let bad_target = execute(
            vec![
                (6, 0, vec![chain(&[10], &[], &[], &[(1, 1)])]),
                (1, 0, vec![single(10, 11)]),
            ],
            &[0],
            &[10],
        );
        assert!(matches!(
            bad_target,
            Err(ShapeError {
                kind: ShapeErrorKind::MalformedFont,
                ..
            })
        ));
        let supported = execute(
            vec![(1, 0, vec![single(10, 11)]), (3, 0, vec![single(10, 11)])],
            &[0],
            &[10],
        )?;
        assert_eq!(glyphs(&supported), [11]);
        let unsupported = execute(vec![(3, 0, vec![single(10, 11)])], &[0], &[10]);
        assert!(matches!(
            unsupported,
            Err(ShapeError {
                kind: ShapeErrorKind::UnsupportedLookup,
                ..
            })
        ));
        let unsupported_format = execute(vec![(6, 0, vec![words(&[1])])], &[0], &[10]);
        assert!(matches!(
            unsupported_format,
            Err(ShapeError {
                kind: ShapeErrorKind::UnsupportedLookup,
                ..
            })
        ));
        Ok(())
    }
}
