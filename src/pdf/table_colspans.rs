//! Measured horizontal table cells and their logical PDF ownership.
//!
//! Row spans and panels that cut a merged cell keep their rectangular projection.
//! A validated horizontal span wraps once at its actual combined cell measure.

use super::{Line, RenderWarning, SNode, TableCellMeasure, TableColumnMetrics};
use crate::ast::{Block, TableColumnSpan};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(super) fn has_spans(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Table(table) => table.column_spans().is_some_and(|spans| !spans.is_empty()),
        Block::BlockQuote(blocks) | Block::FootnoteDefinition { blocks, .. } => has_spans(blocks),
        Block::List(list) => list.items.iter().any(|item| has_spans(&item.blocks)),
        _ => false,
    })
}

pub(super) fn append_warnings(lines: &[Line], warnings: &mut Vec<RenderWarning>) {
    if lines.iter().any(|line| {
        line.table_source_row
            .as_ref()
            .is_some_and(|row| row.col_span_fallback)
    }) {
        warnings.push(RenderWarning::TableSpanFallback);
    }
}

/// Project admitted geometry into a panel's sorted, unique source columns.
/// Every intersecting span must be complete. A partial span selects rectangular
/// layout for this panel; spans entirely outside it have no effect. In particular,
/// a repeated context column cannot acquire the missing remainder of its span.
pub(super) fn project<'a>(
    spans: &'a [TableColumnSpan],
    columns: Option<&[usize]>,
) -> Option<Cow<'a, [TableColumnSpan]>> {
    let Some(columns) = columns.filter(|_| !spans.is_empty()) else {
        return Some(Cow::Borrowed(spans));
    };
    let mut projected = Vec::new();
    let mut remaining = spans;
    while let Some(first) = remaining.first() {
        let count = remaining.partition_point(|span| span.row == first.row);
        let (row_spans, later_rows) = remaining.split_at(count);
        let mut previous = None;
        // Search only selected source columns in each span-bearing row. Walking
        // every span for every panel would multiply a wide table's metadata.
        for &column in columns {
            let insertion = row_spans.partition_point(|span| span.column <= column);
            let Some(index) = insertion.checked_sub(1) else {
                continue;
            };
            let span = &row_spans[index];
            if column >= span.column + span.span || previous == Some(index) {
                continue;
            }
            previous = Some(index);
            let start = columns.partition_point(|&column| column < span.column);
            let end = columns.partition_point(|&column| column < span.column + span.span);
            if end - start != span.span {
                return None;
            }
            projected.push(TableColumnSpan {
                row: span.row,
                column: start,
                span: span.span,
            });
        }
        remaining = later_rows;
    }
    Some(Cow::Owned(projected))
}

/// Zero identifies a covered slot; other entries are the logical width.
/// Ordinary rows retain no extra allocation.
pub(super) fn row(spans: &[TableColumnSpan], row: usize, columns: usize) -> Option<Arc<[u32]>> {
    let start = spans.partition_point(|span| span.row < row);
    let end = spans.partition_point(|span| span.row <= row);
    if start == end {
        return None;
    }
    let mut widths = vec![1; columns];
    for span in &spans[start..end] {
        widths[span.column] = span.span as u32;
        widths[span.column + 1..span.column + span.span].fill(0);
    }
    Some(widths.into())
}

pub(super) fn span(row: Option<&[u32]>, column: usize) -> usize {
    row.and_then(|widths| widths.get(column))
        .copied()
        .unwrap_or(1) as usize
}

pub(super) fn width(columns: &[f32], column: usize, span: usize, gutter: f32) -> f32 {
    if span <= 1 {
        return columns.get(column).copied().unwrap_or(0.0);
    }
    columns[column..column + span].iter().sum::<f32>() + gutter * (span - 1) as f32
}

/// Feed each participating column its share of measured spanning demand.
/// Final wrapping uses the actual combined measure. Keep only scalar demand:
/// copying token-sized measurement vectors into every covered column would
/// multiply memory by the authored span width.
pub(super) fn measure(
    columns: &mut [TableColumnMetrics],
    column: usize,
    span: usize,
    cell: TableCellMeasure,
) {
    if span == 0 {
        return;
    }
    if span == 1 {
        columns[column].push(cell);
        return;
    }
    let share = 1.0 / span as f32;
    for target in &mut columns[column..column + span] {
        target.min_content = target.min_content.max(cell.min_content * share);
        target.max_content = target.max_content.max(cell.max_content * share);
    }
}

pub(super) fn associate_headers(nodes: &mut [SNode]) {
    let spanned: BTreeSet<_> = nodes
        .iter()
        .filter(|node| node.table_col_span > 1)
        .filter_map(|node| node.table_column.map(|(table, _)| table))
        .collect();
    if spanned.is_empty() {
        return;
    }
    let mut headers: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for node in nodes.iter().filter(|node| node.scope_column) {
        if let Some((table, column)) = node.table_column
            && spanned.contains(&table)
        {
            headers
                .entry(table)
                .or_default()
                .push((column, node.table_col_span));
        }
    }
    for header in headers.values_mut() {
        header.sort_unstable();
    }
    for node in nodes.iter_mut().filter(|node| !node.scope_column) {
        let Some((table, column)) = node.table_column else {
            continue;
        };
        if let Some(header) = headers.get(&table) {
            let end = column.saturating_add(node.table_col_span);
            let first =
                header.partition_point(|&(start, width)| start.saturating_add(width) <= column);
            node.table_headers = header[first..]
                .iter()
                .take_while(|&&(start, _)| start < end)
                .map(|&(start, _)| start)
                .collect();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cell(row: usize, column: usize, span: usize) -> TableColumnSpan {
        TableColumnSpan { row, column, span }
    }

    #[test]
    fn panel_projection_keeps_sparse_rows_ordered_and_origins_unique() {
        let spans = [
            cell(0, 2, 2),
            cell(0, 6, 3),
            cell(0, 20, 2),
            cell(7, 1, 2),
            cell(7, 6, 2),
            cell(7, 10, 3),
            cell(40, 8, 2),
        ];
        let columns = [0, 6, 7, 8, 9, 10, 11, 12];
        assert_eq!(
            project(&spans, Some(&columns)).unwrap().as_ref(),
            &[cell(0, 1, 3), cell(7, 1, 2), cell(7, 5, 3), cell(40, 3, 2)]
        );
        assert!(project(&spans, Some(&[0, 30, 31])).unwrap().is_empty());
    }

    #[test]
    fn a_partial_span_in_a_later_row_rejects_the_complete_panel() {
        let spans = [cell(0, 6, 2), cell(3, 0, 2)];
        assert!(project(&spans, Some(&[0, 6, 7])).is_none());
    }
}
