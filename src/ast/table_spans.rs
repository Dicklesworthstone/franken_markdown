//! Shared, sparse occupation of validated rectangular table cells.

use super::{Table, TableColumnSpan, TableRowSpan};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

/// The origin and full extent of a logical table cell.
///
/// A cursor returns the same owner for every physical slot in a merged cell.
/// The slot is an origin exactly when its coordinates equal `row` and `column`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableCellSpan {
    pub row: usize,
    pub column: usize,
    pub row_span: usize,
    pub column_span: usize,
}

/// Borrowed horizontal and vertical metadata admitted by [`Table::spans`].
///
/// Renderers may also construct this view over already validated projections.
/// Callers supplying a table should validate the complete table instead: a
/// standalone view cannot check whether covered source slots contain text.
#[derive(Debug, Clone, Copy, Default)]
pub struct TableSpans<'a> {
    pub columns: &'a [TableColumnSpan],
    pub rows: &'a [TableRowSpan],
}

impl<'a> TableSpans<'a> {
    /// Merged rectangles in origin order, joining matching row/column entries.
    pub fn rectangles(self) -> impl Iterator<Item = TableCellSpan> + 'a {
        Rectangles {
            columns: self.columns,
            rows: self.rows,
        }
    }

    /// Sweep rows without expanding spans into another dense table grid.
    #[must_use]
    pub fn cursor(self) -> TableSpanCursor<'a> {
        TableSpanCursor {
            source: self,
            remaining: Rectangles {
                columns: self.columns,
                rows: self.rows,
            },
            row: None,
            occupied: Occupied::default(),
        }
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.columns.is_empty() && self.rows.is_empty()
    }
}

#[derive(Clone, Copy)]
struct Rectangles<'a> {
    columns: &'a [TableColumnSpan],
    rows: &'a [TableRowSpan],
}

impl Rectangles<'_> {
    fn next_if_row(&mut self, row: usize) -> Option<TableCellSpan> {
        let mut next = *self;
        let cell = next.next().filter(|cell| cell.row <= row)?;
        *self = next;
        Some(cell)
    }
}

impl Iterator for Rectangles<'_> {
    type Item = TableCellSpan;

    fn next(&mut self) -> Option<Self::Item> {
        let column = self.columns.first();
        let row = self.rows.first();
        let origin = match (column, row) {
            (Some(column), Some(row)) => (column.row, column.column).min((row.row, row.column)),
            (Some(column), None) => (column.row, column.column),
            (None, Some(row)) => (row.row, row.column),
            (None, None) => return None,
        };
        let mut result = TableCellSpan {
            row: origin.0,
            column: origin.1,
            row_span: 1,
            column_span: 1,
        };
        if let Some(column) = column.filter(|cell| (cell.row, cell.column) == origin) {
            result.column_span = column.span;
            self.columns = &self.columns[1..];
        }
        if let Some(row) = row.filter(|cell| (cell.row, cell.column) == origin) {
            result.row_span = row.span;
            self.rows = &self.rows[1..];
        }
        Some(result)
    }
}

#[derive(Default)]
struct Occupied {
    cells: BTreeMap<usize, TableCellSpan>,
    until: BinaryHeap<Reverse<(usize, usize)>>,
}

impl Occupied {
    fn expire(&mut self, row: usize) {
        while let Some(&Reverse((end, column))) = self.until.peek() {
            if end > row {
                break;
            }
            self.until.pop();
            self.cells.remove(&column);
        }
    }

    fn insert(&mut self, cell: TableCellSpan) {
        self.until.push(Reverse((
            cell.row.saturating_add(cell.row_span),
            cell.column,
        )));
        self.cells.insert(cell.column, cell);
    }

    fn cell(&self, column: usize) -> Option<TableCellSpan> {
        self.cells
            .range(..=column)
            .next_back()
            .map(|(_, &cell)| cell)
            .filter(|cell| column < cell.column.saturating_add(cell.column_span))
    }
}

/// A row sweep retaining only the intervals that still occupy the current row.
///
/// Advance monotonically for `O(spans log active_spans)` metadata work. Moving
/// backwards is supported by restarting the sweep. Cell queries do not allocate.
pub struct TableSpanCursor<'a> {
    source: TableSpans<'a>,
    remaining: Rectangles<'a>,
    row: Option<usize>,
    occupied: Occupied,
}

impl TableSpanCursor<'_> {
    pub fn advance_to(&mut self, row: usize) {
        if self.row.is_some_and(|previous| row < previous) {
            self.remaining = Rectangles {
                columns: self.source.columns,
                rows: self.source.rows,
            };
            self.occupied = Occupied::default();
        }
        while let Some(cell) = self.remaining.next_if_row(row) {
            self.occupied.expire(cell.row);
            self.occupied.insert(cell);
        }
        self.occupied.expire(row);
        self.row = Some(row);
    }

    /// The selected physical row (zero before the first advance).
    #[must_use]
    pub fn row(&self) -> usize {
        self.row.unwrap_or(0)
    }

    /// Return the logical owner of this physical column in the selected row.
    #[must_use]
    pub fn cell(&self, column: usize) -> TableCellSpan {
        self.occupied.cell(column).unwrap_or(TableCellSpan {
            row: self.row.unwrap_or(0),
            column,
            row_span: 1,
            column_span: 1,
        })
    }
}

pub(super) fn validate(table: &Table) -> Option<TableSpans<'_>> {
    let spans = TableSpans {
        columns: &table.col_spans,
        rows: &table.row_spans,
    };
    if spans.rows.is_empty() {
        // Keep the established, allocation-free horizontal admission path.
        let mut previous = None;
        for span in spans.columns {
            let row = if span.row == 0 {
                &table.head
            } else {
                table.rows.get(span.row - 1)?
            };
            let end = span.column.checked_add(span.span)?;
            if span.span < 2
                || end > row.len()
                || previous.is_some_and(|(prev_row, prev_end)| {
                    span.row < prev_row || (span.row == prev_row && span.column < prev_end)
                })
                || row
                    .get(span.column + 1..end)?
                    .iter()
                    .any(|cell| !cell.is_empty())
            {
                return None;
            }
            previous = Some((span.row, end));
        }
        return Some(spans);
    }
    if spans.columns.iter().any(|cell| cell.span < 2)
        || spans.rows.iter().any(|cell| cell.span < 2)
        || spans
            .columns
            .windows(2)
            .any(|pair| (pair[0].row, pair[0].column) >= (pair[1].row, pair[1].column))
        || spans
            .rows
            .windows(2)
            .any(|pair| (pair[0].row, pair[0].column) >= (pair[1].row, pair[1].column))
    {
        return None;
    }
    let row_count = table.rows.len().checked_add(1)?;
    let mut occupied = Occupied::default();
    for cell in spans.rectangles() {
        let end_row = cell.row.checked_add(cell.row_span)?;
        let end_column = cell.column.checked_add(cell.column_span)?;
        if end_row > row_count {
            return None;
        }
        occupied.expire(cell.row);
        if occupied
            .cells
            .range(..end_column)
            .next_back()
            .is_some_and(|(_, previous)| {
                previous.column.saturating_add(previous.column_span) > cell.column
            })
        {
            return None;
        }
        for row_index in cell.row..end_row {
            let row = if row_index == 0 {
                &table.head
            } else {
                table.rows.get(row_index - 1)?
            };
            let covered = row.get(cell.column..end_column)?;
            let start = usize::from(row_index == cell.row);
            if covered[start..].iter().any(|cell| !cell.is_empty()) {
                return None;
            }
        }
        occupied.insert(cell);
    }
    Some(spans)
}
