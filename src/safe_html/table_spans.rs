//! Bounded rectangular projection of HTML table spans.
//!
//! Preserve each authored cell at its HTML grid origin and retain its full
//! horizontal and vertical extent. Overlapping spans and spans requiring
//! additional implied rows keep the original text fallback.

use crate::ast::{Inline, TableColumnSpan, TableRowSpan};

pub(super) struct Cell {
    pub inlines: Vec<Inline>,
    columns: usize,
    rows: usize,
}

impl Cell {
    pub fn new(attributes: &[(String, String)]) -> Self {
        Self {
            inlines: Vec::new(),
            columns: span_value(attributes, "colspan", 1000).unwrap_or(1).max(1),
            rows: span_value(attributes, "rowspan", 65534).unwrap_or(1),
        }
    }
}

pub(super) struct Row {
    pub cells: Vec<Cell>,
    pub group: usize,
    pub footer: bool,
}

impl Row {
    pub fn new(group: usize, footer: bool) -> Self {
        Self {
            cells: Vec::new(),
            group,
            footer,
        }
    }
}

/// Apply exactly the sanitizer's existing admission before interpreting the
/// HTML span value. Wider browser integer-prefix recovery must not create a
/// native span that the safe HTML output dropped. Saturate at the HTML limit.
fn span_value(attributes: &[(String, String)], name: &str, limit: usize) -> Option<usize> {
    // The sanitizer omits rejected duplicate attributes before a browser sees
    // them. Match its first retained value, not simply the first raw value.
    let source = attributes.iter().find_map(|(key, value)| {
        let value = value.trim();
        (key == name && super::is_digits(value, false)).then_some(value)
    })?;
    let mut value = 0usize;
    for digit in source.bytes() {
        value = (value * 10 + usize::from(digit - b'0')).min(limit);
    }
    Some(value)
}

pub(super) struct Plan {
    pub columns: usize,
    pub row_spans: Vec<TableRowSpan>,
    origins: Vec<Vec<usize>>,
    targets: Vec<usize>,
}

impl Plan {
    /// Keep geometry in final row order, including deferred footer groups.
    /// Vertical extents are resolved during occupation planning, so the same
    /// origin can retain both dimensions of its merged rectangle.
    pub fn column_spans(&self, rows: &[Row]) -> Vec<TableColumnSpan> {
        let mut spans = Vec::new();
        for ((row, origins), &target) in rows.iter().zip(&self.origins).zip(&self.targets) {
            for (cell, &column) in row.cells.iter().zip(origins) {
                if cell.columns > 1 {
                    spans.push(TableColumnSpan {
                        row: target,
                        column,
                        span: cell.columns,
                    });
                }
            }
        }
        spans.sort_unstable_by_key(|span| (span.row, span.column));
        spans
    }

    pub fn into_grid(self, rows: Vec<Row>) -> Vec<Vec<Vec<Inline>>> {
        let mut grid = vec![vec![Vec::new(); self.columns]; rows.len()];
        for ((row, origins), target) in rows.into_iter().zip(self.origins).zip(self.targets) {
            for (cell, column) in row.cells.into_iter().zip(origins) {
                grid[target][column] = cell.inlines;
            }
        }
        grid
    }
}

/// Source-linear planning plus at most the admitted rectangular-grid work.
/// Only one occupation row is retained; there is no rowspan-by-colspan loop
/// and no dense grid is allocated before every row is admitted.
pub(super) fn plan(rows: &[Row], padding_budget: usize) -> Option<Plan> {
    let source_cells = rows
        .iter()
        .try_fold(0usize, |count, row| count.checked_add(row.cells.len()))?;
    let mut columns = 0usize;
    let mut occupied_until: Vec<usize> = Vec::new();
    let mut origins = vec![Vec::new(); rows.len()];
    let mut targets = vec![0; rows.len()];
    let mut row_spans = Vec::new();
    // The HTML table algorithm defers tfoot groups until after every ordinary
    // row group, even when the footer occurred first in source order.
    let order: Vec<usize> = [false, true]
        .into_iter()
        .flat_map(|footer| {
            rows.iter()
                .enumerate()
                .filter(move |(_, row)| row.footer == footer)
                .map(|(index, _)| index)
        })
        .collect();
    let mut group_end = 0usize;
    for (index, &source_index) in order.iter().enumerate() {
        let row = &rows[source_index];
        if index == group_end {
            group_end = index + 1;
            while group_end < rows.len() && rows[order[group_end]].group == row.group {
                group_end += 1;
            }
        }
        let mut column = 0usize;
        let mut row_origins = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            // HTML advances past already occupied starting slots. An overlap
            // later inside this cell's colspan is a table-model error, not
            // permission to move the whole cell to an unrelated column.
            while occupied_until
                .get(column)
                .is_some_and(|&until| until > index)
            {
                column += 1;
            }
            let end = column.checked_add(cell.columns)?;
            let next_columns = columns.max(end);
            if next_columns
                .checked_mul(rows.len())?
                .saturating_sub(source_cells)
                > padding_budget
            {
                return None;
            }
            let until = if cell.rows == 0 {
                group_end
            } else {
                index.checked_add(cell.rows)?
            };
            // A projected table must not fabricate extra blank source rows or
            // carry a cell into the next thead/tbody/tfoot/implicit row group.
            if until > group_end {
                return None;
            }
            occupied_until.resize(next_columns, 0);
            let slots = &mut occupied_until[column..end];
            if slots.iter().any(|&occupied| occupied > index) {
                return None;
            }
            slots.fill(until);
            if until > index + 1 {
                row_spans.push(TableRowSpan {
                    row: index,
                    column,
                    span: until - index,
                });
            }
            row_origins.push(column);
            columns = next_columns;
            column = end;
        }
        origins[source_index] = row_origins;
        targets[source_index] = index;
    }
    Some(Plan {
        columns,
        row_spans,
        origins,
        targets,
    })
}

pub(super) fn has_spans(rows: &[Row]) -> bool {
    rows.iter().any(|row| {
        row.cells
            .iter()
            .any(|cell| cell.columns != 1 || cell.rows != 1)
    })
}

pub(super) fn source_rows(rows: Vec<Row>) -> Vec<Vec<Vec<Inline>>> {
    rows.into_iter()
        .filter(|row| !row.cells.is_empty())
        .map(|row| row.cells.into_iter().map(|cell| cell.inlines).collect())
        .collect()
}
