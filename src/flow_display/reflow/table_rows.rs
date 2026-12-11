//! Final-width height planning for vertical table owners.

use super::{
    BlockMeta, DisplayBlock, FlowInlineStyle, FlowLayoutError, FlowTextRole, Reflow, discretionary,
    inline_images,
};
use crate::ast::Align;
use crate::text::OwnedTextRun;

impl<F: ?Sized> Reflow<'_, F>
where
    F: FnMut(&str, f32, FlowTextRole, FlowInlineStyle) -> Result<OwnedTextRun, String>,
{
    /// Use the same rich-cell layout as paint, with final column edges and
    /// authorized image dimensions. Scratch display items are released after
    /// each cell; all shaping, lines, links and math still charge the existing
    /// cumulative limits. Prepared rows participate before any prefix emits.
    pub(super) fn table_row_heights<'b>(
        &mut self,
        rows: impl Iterator<Item = (&'b DisplayBlock, &'b BlockMeta)>,
        edges: &[f32],
        x: f32,
        styled: bool,
        image_sources: &inline_images::Sources<'_>,
    ) -> Result<Vec<f32>, FlowLayoutError> {
        let mut heights = Vec::new();
        let mut spanning = Vec::new();
        for (row, (block, meta)) in rows.enumerate() {
            let (cells, role, color) = match block {
                DisplayBlock::TableHeader { cells } => {
                    (cells, FlowTextRole::TableHeader, "heading")
                }
                DisplayBlock::TableRow { cells } => (cells, FlowTextRole::TableCell, "text"),
                _ => break,
            };
            if heights.len() >= self.options.max_items {
                return Err(FlowLayoutError::BudgetExceeded("table row heights"));
            }
            let mut height = self.options.line_height + 8.0;
            for column in 0..edges.len().saturating_sub(1) {
                let columns = meta.cell_column_span(column);
                if columns == 0 {
                    continue;
                }
                let text = cells.get(column).map_or("", String::as_str);
                let runs = super::super::inline::render_runs(
                    meta.cell_runs.get(column).map_or(&[], Vec::as_slice),
                    styled,
                    text.chars().any(discretionary::is_hint),
                );
                self.alignment = meta
                    .table_alignments
                    .get(column)
                    .copied()
                    .unwrap_or(Align::None);
                let cell_x = x + edges[column];
                let cell_width = (x + edges[column + columns]) - cell_x;
                let saved = std::mem::take(&mut self.list);
                let measured = self.inline_image_text(
                    text,
                    &runs,
                    meta.cell_images.get(column).map_or(&[], Vec::as_slice),
                    image_sources,
                    cell_x + 4.0,
                    4.0,
                    cell_width - 8.0,
                    self.options.body_size,
                    self.options.line_height,
                    role,
                    color,
                    meta.span,
                );
                self.list = saved;
                self.alignment = Align::None;
                let required = measured? + 8.0;
                let span = meta.cell_row_span(column);
                if span == 1 {
                    height = height.max(required);
                } else {
                    if spanning.len() >= self.options.max_items {
                        return Err(FlowLayoutError::BudgetExceeded("table row spans"));
                    }
                    spanning.push((row, span, required));
                }
            }
            heights.push(height);
        }
        super::super::table_spans::fit_row_spans(&mut heights, &spanning);
        if heights.iter().any(|height| !height.is_finite()) {
            return Err(FlowLayoutError::BudgetExceeded("table row heights"));
        }
        Ok(heights)
    }
}
