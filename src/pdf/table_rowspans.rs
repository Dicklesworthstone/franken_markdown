//! Coupled row layout and stable ownership for vertically merged PDF cells.
//!
//! Wrap each origin at its final column measure, then assign its physical text
//! lines across the rows it owns. Ordinary cells establish each row's minimum
//! depth; spanning cells add only the deficit across their complete extent.
//! Moving paint never changes the source cell that owns a link or marked run.

use super::{Faces, FlowKind, Line, SKid, SNode, spacing, text_positioning};
use crate::ast::{TableCellSpan, TableSpans};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) struct Geometry {
    pub owners: Vec<Arc<[TableCellSpan]>>,
    pub widths: Vec<Option<Arc<[u32]>>>,
    pub repeat_header: bool,
    pub coupled_rows: Vec<std::ops::Range<usize>>,
}

impl Geometry {
    pub fn new(spans: TableSpans<'_>, rows: usize, columns: usize) -> Option<Self> {
        if spans.rows.is_empty() {
            return None;
        }
        let mut coupled_rows: Vec<std::ops::Range<usize>> = Vec::new();
        for cell in spans.rows {
            let end = cell.row + cell.span;
            if let Some(previous) = coupled_rows.last_mut()
                && cell.row < previous.end
            {
                previous.end = previous.end.max(end);
            } else {
                coupled_rows.push(cell.row..end);
            }
        }
        let mut cursor = spans.cursor();
        let mut owners = Vec::with_capacity(rows);
        let mut widths = Vec::with_capacity(rows);
        for row in 0..rows {
            cursor.advance_to(row);
            let mut cells = Vec::new();
            let row_widths: Vec<_> = (0..columns)
                .map(|column| {
                    let cell = cursor.cell(column);
                    if cell.column == column && (cell.column_span > 1 || cell.row_span > 1) {
                        cells.push(cell);
                    }
                    if cell.row == row && cell.column == column {
                        cell.column_span as u32
                    } else {
                        0
                    }
                })
                .collect();
            widths.push(
                row_widths
                    .iter()
                    .any(|&width| width != 1)
                    .then(|| row_widths.into()),
            );
            owners.push(cells.into());
        }
        Some(Self {
            owners,
            widths,
            // A cell crossing the single-header boundary cannot be repeated
            // independently of the authored rows it covers.
            repeat_header: !spans.rows.iter().any(|span| span.row == 0),
            coupled_rows,
        })
    }

    fn cell(&self, row: usize, column: usize) -> TableCellSpan {
        owner(&self.owners[row], row, column)
    }
}

/// Sparse active intervals retain one entry per merged owner, never one per
/// covered grid slot. Ordinary cells need no persistent owner allocation.
pub(super) fn owner(cells: &[TableCellSpan], row: usize, column: usize) -> TableCellSpan {
    let end = cells.partition_point(|cell| cell.column <= column);
    end.checked_sub(1)
        .and_then(|index| cells.get(index))
        .filter(|cell| column < cell.column + cell.column_span)
        .copied()
        .unwrap_or(TableCellSpan {
            row,
            column,
            row_span: 1,
            column_span: 1,
        })
}

pub(super) struct RowLayout {
    pub lines: Vec<Line>,
    pub cell_depths: Vec<usize>,
}

pub(super) struct Layout<'a> {
    pub spacing: spacing::Policy,
    pub faces: &'a Faces,
    pub left: f32,
    pub column_widths: &'a [f32],
    pub gutter: f32,
}

/// Preserve complete wrapped content while sharing its height among source
/// rows. Slot counts are conservative: final ink extents and padding are
/// stamped after merging and remain authoritative for PDF pagination.
pub(super) fn distribute(
    original: Vec<RowLayout>,
    geometry: &Geometry,
    layout: Layout<'_>,
) -> Vec<Vec<Line>> {
    let mut depths: Vec<usize> = original
        .iter()
        .enumerate()
        .map(|(row, wrapped)| {
            wrapped
                .cell_depths
                .iter()
                .enumerate()
                .filter(|(column, _)| {
                    let cell = geometry.cell(row, *column);
                    cell.row == row && cell.column == *column && cell.row_span == 1
                })
                .map(|(_, &depth)| depth)
                .max()
                .unwrap_or(1)
                .max(1)
        })
        .collect();
    for (row, (wrapped, owners)) in original.iter().zip(&geometry.owners).enumerate() {
        for cell in owners.iter() {
            if cell.row != row || cell.row_span == 1 {
                continue;
            }
            let covered = &mut depths[row..row + cell.row_span];
            let available = covered.iter().sum::<usize>();
            let missing = wrapped.cell_depths[cell.column].saturating_sub(available);
            let each = missing / covered.len();
            let extra = missing % covered.len();
            for (index, depth) in covered.iter_mut().enumerate() {
                *depth += each + usize::from(index < extra);
            }
        }
    }

    let mut starts = Vec::with_capacity(depths.len() + 1);
    starts.push(0usize);
    for &depth in &depths {
        starts.push(starts.last().copied().unwrap_or(0) + depth);
    }
    let mut rows: Vec<Vec<Line>> = original
        .iter()
        .zip(&geometry.owners)
        .zip(&depths)
        .enumerate()
        .map(|(row, ((wrapped, owners), &depth))| {
            let mut template = wrapped.lines[0].clone();
            template.segs.clear();
            template.table_cols.clear();
            template.text_ink = (0.0, 0.0);
            template.grid = None;
            let shades = shade_ranges(owners, row, &layout);
            template.shade = !shades.is_empty();
            template.rule_x = layout.left;
            if let Some(source) = &mut template.table_source_row {
                source.row_owners = Some(Arc::clone(owners));
                source.shade_ranges = Some(shades.into());
                source.repeat_header = geometry.repeat_header;
            }
            let last_gap = if row == 0 || row + 1 == depths.len() {
                3.0
            } else {
                2.5
            };
            (0..depth)
                .map(|index| {
                    let mut line = template.clone();
                    line.flow.index = index;
                    line.flow.count = depth;
                    line.gap_after =
                        layout
                            .spacing
                            .table_gap(if index + 1 == depth { last_gap } else { 1.0 });
                    line.spacing = layout.spacing.table_line(line.size, index, depth);
                    line
                })
                .collect()
        })
        .collect();

    for (row, wrapped) in original.into_iter().enumerate() {
        for (index, line) in wrapped.lines.into_iter().enumerate() {
            // Every origin's depth constraint was satisfied above, so this
            // slot is within that cell's complete vertical extent.
            let slot = starts[row] + index;
            let target_row = starts.partition_point(|&start| start <= slot) - 1;
            let target = &mut rows[target_row][slot - starts[target_row]];
            target.segs.extend(line.segs);
            target.table_cols.extend(line.table_cols);
        }
    }
    for row in &mut rows {
        for line in row.iter_mut() {
            // Earlier spanning owners and this row's ordinary cells can have
            // interleaved columns. Stable ordering preserves styled run order.
            let mut content: Vec<_> = std::mem::take(&mut line.table_cols)
                .into_iter()
                .zip(std::mem::take(&mut line.segs))
                .collect();
            content.sort_by_key(|(column, _)| *column);
            for (column, seg) in content {
                line.table_cols.push(column);
                line.segs.push(seg);
            }
        }
        text_positioning::stamp_lines(row, layout.faces);
    }
    rows
}

/// Stripe the owning cell's entire rectangle, including covered source rows.
/// The stored bit patterns keep TableSourceRow's exact equality semantics.
fn shade_ranges(cells: &[TableCellSpan], row: usize, layout: &Layout<'_>) -> Vec<(u32, u32)> {
    let mut result = Vec::new();
    let mut x = layout.left;
    let mut start = None;
    for (column, width) in layout.column_widths.iter().enumerate() {
        let cell = owner(cells, row, column);
        let shade = cell.row > 0 && (cell.row - 1).is_multiple_of(2);
        if shade {
            start.get_or_insert(x);
        } else if let Some(begin) = start.take() {
            result.push((begin.to_bits(), x.to_bits()));
        }
        x += width + layout.gutter;
    }
    if let Some(begin) = start {
        result.push((begin.to_bits(), x.to_bits()));
    }
    result
}

/// A fully covered source row has no new cell marks. Preserve its empty /TR
/// nevertheless, so /RowSpan counts the original physical rows exactly.
pub(super) fn complete_rows(nodes: &mut Vec<SNode>) {
    let mut required = BTreeMap::<usize, u32>::new();
    for cell in nodes.iter().filter(|node| node.table_row_span > 1) {
        let parent = &nodes[cell.parent];
        if let Some(row) = parent.table_row {
            let end = row.saturating_add(cell.table_row_span);
            required
                .entry(parent.parent)
                .and_modify(|current| *current = (*current).max(end))
                .or_insert(end);
        }
    }
    for (table, end) in required {
        let mut rows: BTreeMap<_, _> = nodes[table]
            .kids
            .iter()
            .filter_map(|kid| match kid {
                SKid::Node(index) => nodes[*index].table_row.map(|row| (row, *index)),
                _ => None,
            })
            .collect();
        for row in 0..end {
            rows.entry(row).or_insert_with(|| {
                let index = nodes.len();
                nodes.push(SNode {
                    tag: "TR",
                    language: None,
                    parent: table,
                    kids: Vec::new(),
                    alt: None,
                    bbox: None,
                    scope_column: false,
                    table_column: None,
                    table_col_span: 1,
                    table_row_span: 1,
                    table_row: Some(row),
                    table_headers: Vec::new(),
                    note: None,
                    list_numbering: None,
                    page: None,
                });
                index
            });
        }
        nodes[table].kids = rows.into_values().map(SKid::Node).collect();
    }
}

pub(super) fn is_header(line: &Line, column: u32) -> bool {
    line.table_source_row
        .as_ref()
        .map_or(line.flow.kind == FlowKind::TableHeader, |row| {
            row.owner(column).row == 0
        })
}
