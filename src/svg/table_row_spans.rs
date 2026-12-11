//! Coupled row heights and cell boundaries for vertically merged SVG tables.

use super::{Align, Ink, Inline, Op, Poster, RStyle, Table, Word, cell_padding};
use crate::table_columns::Projection;

impl Poster {
    /// Measure every owner at its final column width before assigning row
    /// positions. Only heights survive this pass; rich cells are wrapped one
    /// at a time, so a large table does not retain a second shaped document.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn rowspanned_table(
        &mut self,
        table: &Table,
        columns: &[usize],
        aligns: &[Align],
        widths: &[f64],
        projection: &Projection<'_>,
        left: f64,
        right: f64,
    ) {
        let size = f64::from(self.scale.table);
        let leading = size * 1.35;
        let pad_y = self.table_pad_y;
        let row_count = table.rows.len() + 1;
        let geometry = projection.geometry();
        let mut heights = vec![leading + 2.0 * pad_y; row_count];
        let mut spanning = Vec::new();
        let mut cursor = geometry.cursor();
        for (row_index, cells) in std::iter::once(&table.head).chain(&table.rows).enumerate() {
            cursor.advance_to(row_index);
            for column in 0..columns.len() {
                let cell = cursor.cell(column);
                if cell.row != row_index || cell.column != column {
                    continue;
                }
                let width = widths[column..column + cell.column_span]
                    .iter()
                    .sum::<f64>();
                let origin = if row_index == 0 {
                    projection.header_column(column, columns[column])
                } else {
                    columns[column]
                };
                let lines = self.rowspan_cell_lines(
                    cells.get(origin).map_or(&[], Vec::as_slice),
                    row_index == 0,
                    width,
                    size,
                );
                let required = lines
                    .iter()
                    .map(|line| self.line_metrics(line, size * 0.8, leading).1)
                    .sum::<f64>()
                    .max(leading)
                    + 2.0 * pad_y;
                if cell.row_span == 1 {
                    heights[row_index] = heights[row_index].max(required);
                } else {
                    spanning.push((row_index, cell.row_span, required));
                }
            }
        }
        // Single-row demand is final before merged demand is distributed.
        // Increasing any participating row cannot invalidate an earlier span.
        for (row, span, required) in spanning {
            let rows = &mut heights[row..row + span];
            let deficit = required - rows.iter().sum::<f64>();
            if deficit > 0.0 {
                let extra = deficit / span as f64;
                for height in rows.iter_mut() {
                    *height += extra;
                }
                // Keep the final decision outward-rounded after floating
                // division, so the cell never loses its last baseline.
                let remainder = (required - rows.iter().sum::<f64>()).max(0.0);
                rows[span - 1] += remainder;
            }
        }
        let mut tops = Vec::with_capacity(row_count + 1);
        tops.push(self.y);
        for &height in &heights {
            tops.push(tops.last().copied().unwrap_or(self.y) + height);
        }
        let mut edges = Vec::with_capacity(widths.len() + 1);
        edges.push(left);
        for &width in widths {
            edges.push(edges.last().copied().unwrap_or(left) + width);
        }
        let table_top = tops[0];
        let table_bottom = tops[row_count];
        self.ops.push(Op::Rect {
            x: left,
            y: table_top,
            w: right - left,
            h: heights[0],
            fill: Ink::BgSubtle,
            stroke: None,
        });
        // Header owners keep their fill across the same rows as their text
        // and border. Emit all fills before any glyphs to preserve paint order.
        let mut cursor = geometry.cursor();
        cursor.advance_to(0);
        for column in 0..columns.len() {
            let cell = cursor.cell(column);
            if cell.row == 0 && cell.column == column && cell.row_span > 1 {
                self.ops.push(Op::Rect {
                    x: edges[column],
                    y: table_top,
                    w: edges[column + cell.column_span] - edges[column],
                    h: tops[cell.row_span] - table_top,
                    fill: Ink::BgSubtle,
                    stroke: None,
                });
            }
        }

        let mut cursor = geometry.cursor();
        for (row_index, cells) in std::iter::once(&table.head).chain(&table.rows).enumerate() {
            cursor.advance_to(row_index);
            for column in 0..columns.len() {
                let cell = cursor.cell(column);
                if cell.row != row_index || cell.column != column {
                    continue;
                }
                let width = widths[column..column + cell.column_span]
                    .iter()
                    .sum::<f64>();
                let origin = if row_index == 0 {
                    projection.header_column(column, columns[column])
                } else {
                    columns[column]
                };
                let lines = self.rowspan_cell_lines(
                    cells.get(origin).map_or(&[], Vec::as_slice),
                    row_index == 0,
                    width,
                    size,
                );
                let padding = cell_padding(width, size, self.table_pad_x);
                let inner = width - 2.0 * padding;
                let mut top = tops[row_index] + pad_y;
                for line in lines {
                    let line_width = self.words_width(&line, size);
                    let x = edges[column]
                        + padding
                        + match aligns[origin] {
                            Align::Center => (inner - line_width) * 0.5,
                            Align::Right | Align::Decimal => inner - line_width,
                            Align::None | Align::Left => 0.0,
                        };
                    let (ascent, height) = self.line_metrics(&line, size * 0.8, leading);
                    self.draw_words(&line, x, top + ascent, size);
                    top += height;
                }
            }
            // Draw a row boundary only where it is an authored cell edge.
            // Coalescing adjacent exposed columns keeps a wide grid compact.
            let boundary_row = row_index + 1;
            let mut start = None;
            for column in 0..=columns.len() {
                let exposed = column < columns.len() && {
                    let cell = cursor.cell(column);
                    cell.row + cell.row_span == boundary_row
                };
                match (start, exposed) {
                    (None, true) => start = Some(column),
                    (Some(from), false) => {
                        self.ops.push(Op::Rule {
                            x1: edges[from],
                            y1: tops[boundary_row],
                            x2: if column == columns.len() {
                                right
                            } else {
                                edges[column]
                            },
                            y2: tops[boundary_row],
                            ink: Ink::BorderMuted,
                            w: 0.5,
                        });
                        start = None;
                    }
                    _ => {}
                }
            }
            for (column, &edge) in edges.iter().enumerate().take(columns.len()).skip(1) {
                let before = cursor.cell(column - 1);
                let after = cursor.cell(column);
                if (before.row, before.column) != (after.row, after.column) {
                    self.ops.push(Op::Rule {
                        x1: edge,
                        y1: tops[row_index],
                        x2: edge,
                        y2: tops[row_index + 1],
                        ink: Ink::BorderMuted,
                        w: 0.5,
                    });
                }
            }
        }
        for top in [table_top, table_bottom] {
            self.ops.push(Op::Rule {
                x1: left,
                y1: top,
                x2: right,
                y2: top,
                ink: Ink::Border,
                w: 0.75,
            });
        }
        self.y = table_bottom + f64::from(self.scale.body) * 0.7;
    }

    fn rowspan_cell_lines(
        &self,
        cell: &[Inline],
        header: bool,
        width: f64,
        size: f64,
    ) -> Vec<Vec<Word>> {
        let mut pieces = Vec::new();
        self.flatten(
            cell,
            RStyle {
                bold: header,
                ..RStyle::BODY
            },
            &mut pieces,
        );
        let padding = cell_padding(width, size, self.table_pad_x);
        self.wrap(&pieces, size, (width - 2.0 * padding).max(1.0))
    }
}
