//! Shared bounded projection of admitted table geometry into column panels.

use crate::ast::TableColumnSpan;
use std::borrow::Cow;

/// Project admitted geometry into a panel's sorted, unique source columns.
/// Every intersecting span must be complete. A partial span selects rectangular
/// layout for this panel; spans entirely outside it have no effect. In particular,
/// a repeated context column cannot acquire the missing remainder of its span.
pub(crate) fn project<'a>(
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
