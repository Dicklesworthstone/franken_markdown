//! Validated HTML table column spans retained through Flow measurement and paint.
//!
//! The public semantic blocks keep their rectangular source slots. Private row
//! metadata turns each origin into one wide painted/accessibility cell, without
//! emitting extra cells or separators for its empty covered slots.

use crate::ast::{TableColumnSpan, TableSpanCursor};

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

/// Retain only rows touched by a merged rectangle. Both maps are admitted
/// before allocation, including source-empty rows covered from above.
pub(super) fn row_maps(
    cursor: &mut TableSpanCursor<'_>,
    row: usize,
    columns: usize,
    available_bytes: usize,
) -> Result<(Vec<usize>, Vec<usize>), FlowDisplayError> {
    cursor.advance_to(row);
    let bytes = columns
        .checked_mul(2 * std::mem::size_of::<usize>())
        .ok_or_else(|| FlowDisplayError::BudgetExceeded("table cell span bytes".to_owned()))?;
    if !(0..columns).any(|column| {
        let cell = cursor.cell(column);
        cell.row != row || cell.column != column || cell.row_span != 1 || cell.column_span != 1
    }) {
        return Ok((Vec::new(), Vec::new()));
    }
    if bytes > available_bytes {
        return Err(FlowDisplayError::BudgetExceeded(
            "table cell span bytes".to_owned(),
        ));
    }
    let mut column_spans = vec![0; columns];
    let mut row_spans = vec![0; columns];
    for column in 0..columns {
        let cell = cursor.cell(column);
        if cell.row == row && cell.column == column {
            column_spans[column] = cell.column_span;
            row_spans[column] = cell.row_span;
        }
    }
    Ok((column_spans, row_spans))
}

impl ResumableFlowDisplay {
    /// Complete admitted table, including continuation rows not emitted by
    /// `step` yet. Width and height planning share exactly this ownership test.
    pub(super) fn table_rows(
        &self,
        block: usize,
    ) -> impl Iterator<Item = (&DisplayBlock, &BlockMeta)> {
        let meta = &self.metadata[block];
        let emitted = self.blocks[block..].iter().zip(&self.metadata[block..]);
        let waiting = self
            .prepared
            .iter()
            .flat_map(|prepared| prepared.iter().map(|item| (&item.block, &item.meta)));
        emitted
            .chain(waiting)
            .filter(|(_, row_meta)| !row_meta.publication_only)
            .enumerate()
            .take_while(move |(offset, (row, row_meta))| {
                *offset == 0
                    || (matches!(row, DisplayBlock::TableRow { .. })
                        && row_meta.span == meta.span
                        && row_meta.list_depth == meta.list_depth
                        && row_meta.quote_depth == meta.quote_depth)
            })
            .map(|(_, row)| row)
    }

    /// Physical column and authored width for each visible cell, in reading order.
    pub(crate) fn table_cell_origins(
        &self,
        block: usize,
    ) -> Option<impl Iterator<Item = (usize, usize, usize)> + '_> {
        let (DisplayBlock::TableHeader { cells } | DisplayBlock::TableRow { cells }) =
            self.blocks.get(block)?
        else {
            return None;
        };
        let meta = self.metadata.get(block)?;
        Some((0..cells.len()).filter_map(move |column| {
            let span = meta.cell_column_span(column);
            (span > 0).then_some((column, span, meta.cell_row_span(column)))
        }))
    }
}

/// Minimal physical row heights with a complete set of merged-cell demands.
/// Only positive increases are applied, so later constraints cannot shrink an
/// earlier owner's containing rectangle. Float rounding is kept outward.
pub(super) fn fit_row_spans(heights: &mut [f32], spans: &[(usize, usize, f32)]) {
    for &(row, span, required) in spans {
        let rows = &mut heights[row..row + span];
        let total = rows.iter().map(|&height| f64::from(height)).sum::<f64>();
        let deficit = f64::from(required) - total;
        if deficit > 0.0 {
            let extra = deficit / span as f64;
            for height in rows.iter_mut() {
                *height = (f64::from(*height) + extra) as f32;
            }
            let missing = required - rows.iter().sum::<f32>();
            if missing > 0.0 {
                rows[span - 1] += missing;
            }
        }
    }
}

pub(super) fn estimated_row_heights<'a>(
    rows: impl Iterator<Item = (&'a DisplayBlock, &'a BlockMeta)>,
    width: f32,
    images: &super::reflow::inline_images::Sources<'_>,
) -> Vec<f32> {
    let mut heights = Vec::new();
    let mut spanning = Vec::new();
    for (row, (block, meta)) in rows.enumerate() {
        let (DisplayBlock::TableHeader { cells } | DisplayBlock::TableRow { cells }) = block else {
            break;
        };
        let header = matches!(block, DisplayBlock::TableHeader { .. });
        let cell_width = width / cells.len().max(1) as f32;
        let mut height = 20.0_f32;
        for (column, text) in cells.iter().enumerate() {
            let columns = meta.cell_column_span(column);
            if columns == 0 {
                continue;
            }
            let required = images
                .estimate_text(
                    text,
                    meta.cell_images.get(column).map_or(&[], Vec::as_slice),
                    0.0,
                    0.0,
                    cell_width * columns as f32,
                    14.0,
                    20.0,
                    if header { "heading" } else { "text" },
                    meta.span,
                )
                .map_or(text.lines().count().max(1) as f32 * 20.0, |content| {
                    content.height
                });
            let span = meta.cell_row_span(column);
            if span == 1 {
                height = height.max(required);
            } else {
                spanning.push((row, span, required));
            }
        }
        heights.push(height);
    }
    fit_row_spans(&mut heights, &spanning);
    heights
}

impl BlockMeta {
    pub(super) fn cell_column_span(&self, column: usize) -> usize {
        self.table_col_spans.get(column).copied().unwrap_or(1)
    }

    pub(super) fn cell_row_span(&self, column: usize) -> usize {
        self.table_row_spans.get(column).copied().unwrap_or(1)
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

#[cfg(test)]
#[path = "table_row_span_tests.rs"]
mod row_tests;
