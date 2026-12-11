//! Admission of the private retained two-dimensional row maps.
#![allow(clippy::unwrap_used)]

use super::row_maps;
use crate::ast::{TableRowSpan, TableSpans};

#[test]
fn both_dimension_maps_are_budgeted_before_allocation() {
    let spans = [TableRowSpan {
        row: 0,
        column: 0,
        span: 2,
    }];
    let geometry = TableSpans {
        columns: &[],
        rows: &spans,
    };
    let mut cursor = geometry.cursor();
    assert!(row_maps(&mut cursor, 0, usize::MAX, usize::MAX).is_err());
    assert!(row_maps(&mut cursor, 0, 2, 2 * std::mem::size_of::<usize>()).is_err());
    assert_eq!(
        row_maps(&mut cursor, 0, 2, 4 * std::mem::size_of::<usize>()).unwrap(),
        (vec![1, 1], vec![2, 1])
    );
    assert_eq!(
        row_maps(&mut cursor, 1, 2, 4 * std::mem::size_of::<usize>()).unwrap(),
        (vec![0, 1], vec![0, 1])
    );
    assert_eq!(
        row_maps(&mut cursor, 2, 2, 0).unwrap(),
        (Vec::new(), Vec::new())
    );
}
