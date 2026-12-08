//! Shared bounded projection of admitted table geometry into column panels.

use crate::ast::TableColumnSpan;
use std::borrow::Cow;

/// Complete cells and the visible portions of header cells in one panel.
/// Header labels may live in an earlier panel; retain their source indices
/// separately from the local columns used for layout and tagging.
pub(crate) struct Projection<'a> {
    pub(crate) spans: Cow<'a, [TableColumnSpan]>,
    pub(crate) cut: bool,
    header_origins: Vec<(usize, usize)>,
}

impl Projection<'_> {
    pub(crate) fn header_column(&self, panel_column: usize, source_column: usize) -> usize {
        self.header_origins
            .binary_search_by_key(&panel_column, |&(column, _)| column)
            .map_or(source_column, |index| self.header_origins[index].1)
    }
}

/// Project admitted geometry into a panel's sorted, unique source columns.
/// Cut body cells retain their rectangular slots; their values are not copied
/// into another panel. A cut header labels each of its visible column groups.
pub(crate) fn project<'a>(
    spans: &'a [TableColumnSpan],
    columns: Option<&[usize]>,
) -> Projection<'a> {
    let mut projection = Projection {
        spans: Cow::Borrowed(spans),
        cut: false,
        header_origins: Vec::new(),
    };
    let Some(columns) = columns.filter(|_| !spans.is_empty()) else {
        return projection;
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
            let visible = end - start;
            if visible != span.span {
                projection.cut = true;
                if span.row != 0 {
                    continue;
                }
                if columns[start] != span.column {
                    projection.header_origins.push((start, span.column));
                }
            }
            if visible > 1 {
                projected.push(TableColumnSpan {
                    row: span.row,
                    column: start,
                    span: visible,
                });
            }
        }
        remaining = later_rows;
    }
    projection.spans = Cow::Owned(projected);
    projection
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
            project(&spans, Some(&columns)).spans.as_ref(),
            &[cell(0, 1, 3), cell(7, 1, 2), cell(7, 5, 3), cell(40, 3, 2)]
        );
        assert!(project(&spans, Some(&[0, 30, 31])).spans.is_empty());
    }

    #[test]
    fn a_cut_body_span_does_not_discard_an_unrelated_header_or_its_source() {
        let spans = [cell(0, 5, 3), cell(3, 0, 2)];
        let panel = project(&spans, Some(&[0, 6, 7]));
        assert!(panel.cut);
        assert_eq!(panel.spans.as_ref(), &[cell(0, 1, 2)]);
        assert_eq!(panel.header_column(1, 6), 5);
        assert_eq!(panel.header_column(0, 0), 0);
    }
}
