//! Glyph classes and lookup filtering for the immutable font being shaped.
//! All offsets remain table-relative and consume the shared layout-read budget.

use super::{Item, Lookup, ShapeError, ShapeErrorKind, Table};

#[derive(Clone, Copy)]
pub(super) struct Gdef<'a> {
    table: Table<'a>,
    glyph_classes: Option<usize>,
    mark_classes: Option<usize>,
    mark_sets: Option<usize>,
}

impl<'a> Gdef<'a> {
    pub(super) fn parse(table: Table<'a>) -> Result<Self, ShapeError> {
        let major = table.u16(0)?;
        let minor = table.u16(2)?;
        if major != 1 || !matches!(minor, 0 | 2 | 3) {
            return Err(ShapeError {
                kind: ShapeErrorKind::UnsupportedLookup,
                ..table.bad(0)
            });
        }
        let optional = |at| {
            if table.u16(at)? == 0 {
                Ok(None)
            } else {
                table.offset(0, at).map(Some)
            }
        };
        let glyph_classes = optional(4)?;
        let mark_classes = optional(10)?;
        let mark_sets = if minor >= 2 { optional(12)? } else { None };
        if minor >= 3 {
            // This path does not apply variation deltas, but a versioned
            // header must still be complete before its fields are used.
            table.u16(14)?;
            table.u16(16)?;
        }
        Ok(Self {
            table,
            glyph_classes,
            mark_classes,
            mark_sets,
        })
    }

    fn glyph_class(self, item: &Item) -> Result<u16, ShapeError> {
        let Some(classes) = self.glyph_classes else {
            return Ok(inferred_class(item));
        };
        let class = self.table.class(classes, item.g.glyph_id)?;
        if class > 4 {
            return Err(self.table.bad(classes));
        }
        Ok(class as u16)
    }

    fn mark_set(self, index: u16) -> Result<usize, ShapeError> {
        let table = self.table;
        let sets = self.mark_sets.ok_or(table.bad(12))?;
        if table.u16(sets)? != 1 || index >= table.u16(sets + 2)? {
            return Err(table.bad(sets));
        }
        let at = sets + 4 + usize::from(index) * 4;
        let distance = (usize::from(table.u16(at)?) << 16) | usize::from(table.u16(at + 2)?);
        sets.checked_add(distance)
            .filter(|&offset| distance != 0 && offset < table.d.len())
            .ok_or(table.bad(at))
    }
}

fn inferred_class(item: &Item) -> u16 {
    if item.mark {
        3
    } else if item.ligature_components != 0 {
        2
    } else {
        1
    }
}

pub(super) struct LookupFilter<'a> {
    flags: u16,
    gdef: Option<Gdef<'a>>,
    mark_set: Option<usize>,
}

impl<'a> LookupFilter<'a> {
    pub(super) fn new(
        table: Table<'_>,
        lookup: &Lookup,
        gdef: Option<Gdef<'a>>,
    ) -> Result<Self, ShapeError> {
        let mark_set = if let Some(index) = lookup.mark_filtering_set {
            Some(gdef.ok_or(table.bad(8))?.mark_set(index)?)
        } else {
            None
        };
        // A filtering set supersedes the attachment-class selector; ignoring
        // every mark supersedes both. The present set field still must resolve.
        if lookup.flags & 0xff00 != 0
            && lookup.flags & 0x18 == 0
            && gdef.is_none_or(|definition| definition.mark_classes.is_none())
        {
            return Err(table.bad(8));
        }
        Ok(Self {
            flags: lookup.flags,
            gdef,
            mark_set,
        })
    }

    pub(super) fn glyph_class(&self, item: &Item) -> Result<u16, ShapeError> {
        match self.gdef {
            Some(definition) => definition.glyph_class(item),
            None => Ok(inferred_class(item)),
        }
    }

    pub(super) fn ignores(&self, item: &Item) -> Result<bool, ShapeError> {
        match self.glyph_class(item)? {
            1 => Ok(self.flags & 2 != 0),
            2 => Ok(self.flags & 4 != 0),
            3 if self.flags & 8 != 0 => Ok(true),
            3 => {
                if let (Some(definition), Some(set)) = (self.gdef, self.mark_set) {
                    return Ok(definition.table.coverage(set, item.g.glyph_id)?.is_none());
                }
                if self.flags & 0xff00 != 0 {
                    let definition = self
                        .gdef
                        .ok_or(super::error(ShapeErrorKind::MalformedFont))?;
                    let classes = definition.mark_classes.ok_or(definition.table.bad(10))?;
                    return Ok(definition.table.class(classes, item.g.glyph_id)?
                        != usize::from(self.flags >> 8));
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}
