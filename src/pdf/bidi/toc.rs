//! Retained directional TOC titles with a physical page-number column.
//!
//! A hanging list can leave less than one intact cluster beside its label.
//! Resolve and admit the complete title once, then share one shaping budget
//! across the reserved-column fit and a possible full-width retry.

use super::*;

pub(in crate::pdf) fn layout_title(
    tokens: &[Tok],
    title_width: f32,
    full_width: f32,
    size: f32,
    faces: &Faces,
) -> Option<Vec<CellWrapLine>> {
    if !tokens.iter().any(|token| needed(&token.text)) {
        return None;
    }
    Some(
        match layout_inner(tokens, title_width, full_width, size, faces) {
            Ok(lines) => lines,
            Err(reason) => {
                remember(faces, reason);
                Vec::new()
            }
        },
    )
}

fn layout_inner(
    tokens: &[Tok],
    title_width: f32,
    full_width: f32,
    size: f32,
    faces: &Faces,
) -> std::result::Result<Vec<CellWrapLine>, String> {
    let source = Source::new(tokens)?;
    let paragraph = BidiParagraph::with_auto_direction(&source.text).map_err(failure)?;
    let mut budget = ShapeBudget::new();
    let cx = ShapingCx {
        faces,
        // The TOC supplies its heading target after layout. Logical source
        // ownership and font/style admission still use the common adapter.
        link_targets: &[],
    };
    let reserved = breaking::cell_layout(
        &source,
        &paragraph,
        title_width.max(1.0),
        size,
        cx,
        &mut budget,
    );
    match reserved {
        Ok(lines) if lines.iter().all(|line| line.width <= title_width + 0.01) => {
            return cells::into_cell_lines(&source, lines);
        }
        Ok(_) | Err(breaking::FitError::ClusterExceedsMeasure) => {}
        Err(error) => return Err(error.message()),
    }

    // Only geometric overflow can retry. Never clear an admission failure or
    // start a fresh work budget to make the second attempt succeed.
    let mut lines = breaking::cell_layout(
        &source,
        &paragraph,
        full_width.max(1.0),
        size,
        cx,
        &mut budget,
    )
    .map_err(breaking::FitError::message)?;
    if lines
        .last()
        .is_some_and(|line| line.width > title_width + 0.01)
    {
        // The page label is a real baseline, counted during pagination and
        // TOC fixed-point resolution just as for an ordinary long title.
        lines.push(breaking::FittedLine {
            segments: Vec::new(),
            width: 0.0,
        });
    }
    cells::into_cell_lines(&source, lines)
}
