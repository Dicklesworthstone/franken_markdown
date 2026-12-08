//! Measured horizontal table cells and their logical PDF ownership.
//!
//! Row spans and cut body cells keep their rectangular slots. Cut headers label
//! their visible columns in each panel.
//! A validated horizontal span wraps once at its actual combined cell measure.

use super::{Line, RenderWarning, SNode, TableCellMeasure, TableColumnMetrics};
use crate::ast::{Block, TableColumnSpan};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(super) use crate::table_columns::project;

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
