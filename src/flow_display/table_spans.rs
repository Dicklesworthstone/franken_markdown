//! Validated HTML table column spans retained through Flow measurement and paint.
//!
//! The public semantic blocks keep their rectangular source slots. Private row
//! metadata turns each origin into one wide painted/accessibility cell, without
//! emitting extra cells or separators for its empty covered slots.

use crate::ast::TableColumnSpan;

use super::{BlockMeta, FlowDisplayError};

pub(super) fn row_map(
    spans: &[TableColumnSpan],
    row: usize,
    columns: usize,
    available_bytes: usize,
) -> Result<Vec<usize>, FlowDisplayError> {
    let start = spans.partition_point(|span| span.row < row);
    let end = start + spans[start..].partition_point(|span| span.row == row);
    if start == end {
        return Ok(Vec::new());
    }
    columns
        .checked_mul(std::mem::size_of::<usize>())
        .filter(|bytes| *bytes <= available_bytes)
        .ok_or_else(|| FlowDisplayError::BudgetExceeded("table column span bytes".to_owned()))?;
    let mut result = vec![1; columns];
    for span in &spans[start..end] {
        result[span.column] = span.span;
        result[span.column + 1..span.column + span.span].fill(0);
    }
    Ok(result)
}

impl BlockMeta {
    pub(super) fn cell_column_span(&self, column: usize) -> usize {
        self.table_col_spans.get(column).copied().unwrap_or(1)
    }

    pub(super) fn table_reading_text(&self, cells: &[String]) -> String {
        if self.table_col_spans.is_empty() {
            return cells.join(" | ");
        }
        cells
            .iter()
            .enumerate()
            .filter(|(column, _)| self.cell_column_span(*column) != 0)
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

/// Increase participating widths only when their combined demand is unmet.
pub(super) fn distribute_deficit(widths: &mut [f64], required: f64) {
    let current = widths.iter().sum::<f64>();
    if required > current {
        let extra = (required - current) / widths.len() as f64;
        for width in widths {
            *width += extra;
        }
    }
}

#[cfg(test)]
#[path = "table_span_tests.rs"]
mod tests;
