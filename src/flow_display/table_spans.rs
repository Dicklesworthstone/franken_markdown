//! Validated HTML table column spans retained through Flow measurement and paint.
//!
//! The public semantic blocks keep their rectangular source slots. Private row
//! metadata turns each origin into one wide painted/accessibility cell, without
//! emitting extra cells or separators for its empty covered slots.

use crate::ast::TableColumnSpan;

use super::{BlockMeta, DisplayBlock, FlowDisplayError, ResumableFlowDisplay};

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

impl ResumableFlowDisplay {
    /// Physical column and authored width for each visible cell, in reading order.
    pub(crate) fn table_cell_origins(
        &self,
        block: usize,
    ) -> Option<impl Iterator<Item = (usize, usize)> + '_> {
        let (DisplayBlock::TableHeader { cells } | DisplayBlock::TableRow { cells }) =
            self.blocks.get(block)?
        else {
            return None;
        };
        let meta = self.metadata.get(block)?;
        Some((0..cells.len()).filter_map(move |column| {
            let span = meta.cell_column_span(column);
            (span > 0).then_some((column, span))
        }))
    }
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

/// Physical columns with no authored cell boundary between them share one
/// width allocation. Every row contributes boundaries before this is built.
/// Storage and all scans remain bounded by the admitted physical column count.
pub(super) struct ColumnGroups {
    boundaries: Vec<usize>,
}

impl ColumnGroups {
    pub(super) fn new(exposed: &[bool]) -> Option<Self> {
        if exposed.iter().all(|boundary| *boundary) {
            return None;
        }
        Some(Self {
            boundaries: exposed
                .iter()
                .enumerate()
                .filter_map(|(column, boundary)| boundary.then_some(column))
                .collect(),
        })
    }

    pub(super) fn collapse(&self, widths: &[f64]) -> Vec<f64> {
        self.boundaries
            .windows(2)
            .map(|range| {
                widths[range[0]..range[1]]
                    .iter()
                    .copied()
                    .fold(1.0_f64, f64::max)
            })
            .collect()
    }

    pub(super) fn span(&self, column: usize, span: usize) -> (usize, usize) {
        let start = self.boundaries.partition_point(|edge| *edge < column);
        let end = self
            .boundaries
            .partition_point(|edge| *edge < column + span);
        (start, end - start)
    }

    pub(super) fn expand(&self, edges: &[f32]) -> Vec<f32> {
        let mut expanded = Vec::with_capacity(self.boundaries.last().copied().unwrap_or(0) + 1);
        expanded.push(0.0);
        for (columns, bounds) in self.boundaries.windows(2).zip(edges.windows(2)) {
            let count = columns[1] - columns[0];
            let left = f64::from(bounds[0]);
            let width = f64::from(bounds[1]) - left;
            for offset in 1..count {
                expanded.push((left + width * offset as f64 / count as f64) as f32);
            }
            // Preserve each visible boundary exactly; only hidden positions
            // interpolate, so adjacent painted cells keep identical edges.
            expanded.push(bounds[1]);
        }
        expanded
    }
}

#[cfg(test)]
#[path = "table_span_tests.rs"]
mod tests;
