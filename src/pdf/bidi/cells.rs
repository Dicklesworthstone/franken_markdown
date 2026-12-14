//! Paragraph-owned directional table cells. Measurement, final cluster fitting
//! and font selection share prose's bounded bidi path; the table remains the
//! owner of physical column order, alignment, borders and pagination.

use super::*;

/// `None` preserves the existing non-directional cell wrapper byte for byte.
/// A directional failure records the same transactional render refusal as
/// prose; it never publishes a partial cell or a legacy glyph fallback.
pub(in crate::pdf) fn layout_cell(
    tokens: &[Tok],
    width: f32,
    size: f32,
    faces: &Faces,
) -> Option<Vec<CellWrapLine>> {
    if !tokens.iter().any(|token| needed(&token.text)) {
        return None;
    }
    Some(match layout_inner(tokens, width, size, faces) {
        Ok(lines) => lines,
        Err(reason) => {
            remember(faces, reason);
            Vec::new()
        }
    })
}

fn layout_inner(
    tokens: &[Tok],
    width: f32,
    size: f32,
    faces: &Faces,
) -> std::result::Result<Vec<CellWrapLine>, String> {
    let source = Source::new(tokens)?;
    let paragraph = BidiParagraph::with_auto_direction(&source.text).map_err(failure)?;
    let mut budget = ShapeBudget::new();
    let lines = breaking::cell_layout(
        &source,
        &paragraph,
        width,
        size,
        ShapingCx {
            faces,
            // Cells keep interned link identity until the enclosing table
            // resolves it. Shaping still enforces source link boundaries.
            link_targets: &[],
        },
        &mut budget,
    )
    .map_err(breaking::FitError::message)?;
    into_cell_lines(&source, lines)
}

/// Cell-style consumers retain logical ownership independently of visual x.
pub(super) fn into_cell_lines(
    source: &Source,
    lines: Vec<breaking::FittedLine>,
) -> std::result::Result<Vec<CellWrapLine>, String> {
    lines
        .into_iter()
        .map(|line| {
            let runs = line
                .segments
                .into_iter()
                .map(|(at, segment)| {
                    let owner = source
                        .owner(at)
                        .ok_or_else(|| failure("missing wrapped cluster source"))?;
                    let run = segment
                        .positioned
                        .ok_or_else(|| failure("missing retained wrapped glyphs"))?;
                    Ok(CellRun {
                        slot: segment.slot,
                        text: segment.text,
                        link: owner.token.link,
                        strike: segment.strike,
                        list_label: segment.list_label,
                        note_spans: segment.note_spans,
                        width: segment.width,
                        positioned: Some(CellPosition { x: segment.x, run }),
                    })
                })
                .collect::<std::result::Result<Vec<_>, String>>()?;
            Ok(CellWrapLine {
                runs,
                width: line.width,
            })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn wrapped(inlines: &[Inline], width: f32) -> std::result::Result<Vec<CellWrapLine>, String> {
        const FONT: &[u8] = include_bytes!("../../../fmd-font/fonts/test-bidi/FmdBidi.ttf");
        let faces = Faces::load(&PdfOptions {
            font_assets: FontAssets {
                body_regular: Some(FONT.to_vec()),
                body_bold: Some(FONT.to_vec()),
                body_italic: Some(FONT.to_vec()),
                body_bold_italic: Some(FONT.to_vec()),
                mono_regular: Some(FONT.to_vec()),
                ..FontAssets::default()
            },
            ..PdfOptions::default()
        })
        .map_err(|error| error.to_string())?;
        let tokens = cell_tokens(inlines, false, &faces, &mut LinkIntern::default());
        layout_inner(&tokens, width, 10.0, &faces)
    }

    #[test]
    fn a_cell_hard_break_retains_the_original_paragraph_direction() {
        let lines = wrapped(
            &[
                Inline::Text("ب".to_string()),
                Inline::HardBreak,
                Inline::Text("12 ab".to_string()),
            ],
            200.0,
        )
        .unwrap();
        assert_eq!(lines.len(), 2);
        let second = &lines[1];
        assert_eq!(
            second
                .runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>(),
            "12 ab"
        );
        let x = |text: &str| {
            second
                .runs
                .iter()
                .find(|run| run.text == text)
                .and_then(|run| run.positioned.as_ref())
                .unwrap()
                .x
        };
        // The line has no strong RTL scalar of its own. Its digits still
        // follow the Latin word visually because the complete cell is RTL.
        assert!(x("1") > x("a"));
    }

    #[test]
    fn an_indivisible_lam_alef_cluster_refuses_an_impossible_cell_measure() {
        let source = [Inline::Text("لا".to_string())];
        let fitting = wrapped(&source, 100.0).unwrap();
        assert_eq!(fitting.len(), 1);
        assert_eq!(fitting[0].runs.len(), 1);
        assert_eq!(fitting[0].runs[0].text, "لا");
        let error = wrapped(&source, 0.1).err().unwrap();
        assert!(error.contains("single shaped cluster exceeds"), "{error}");
    }

    #[test]
    fn joining_across_a_cell_font_change_is_explicitly_refused() {
        let error = wrapped(
            &[
                Inline::Text("ل".to_string()),
                Inline::Strong(vec![Inline::Text("ا".to_string())]),
            ],
            100.0,
        )
        .err()
        .unwrap();
        assert!(error.contains("joining across a font change"), "{error}");
    }
}
