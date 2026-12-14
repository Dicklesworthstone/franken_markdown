//! One diagram admission path for PDF publication and its diagnostic report.

use super::{PdfImageData, RenderWarning, parse_svg_image_asset, seg_text_hash};
use crate::ast::Block;
use crate::diagrams::{DiagramError, DiagramErrorKind};

pub(super) fn prepare(
    source: &str,
    language: &str,
) -> Result<Option<(PdfImageData, String)>, DiagramError> {
    let diagram = crate::diagrams::render_diagram_checked(source, language)?;
    if diagram.kind.is_none() {
        // ASCII artwork deliberately retains a fitted monospace source panel.
        return Ok(None);
    }
    let key = format!("fmd-diagram-{:016x}", seg_text_hash(&diagram.svg));
    let image = parse_svg_image_asset(&key, diagram.svg.as_bytes()).ok_or(DiagramError {
        kind: DiagramErrorKind::Geometry,
        message: "compiled diagram is outside the PDF vector-image profile",
    })?;
    Ok(Some((image, diagram.alternative_text)))
}

pub(super) fn collect_warnings(blocks: &[Block], warnings: &mut Vec<RenderWarning>) {
    for block in blocks {
        match block {
            Block::CodeBlock { lang, code }
                if crate::diagrams::is_diagram_code(code, lang.as_deref().unwrap_or("")) =>
            {
                if let Err(error) = prepare(code, lang.as_deref().unwrap_or("")) {
                    let mut chars = code.chars();
                    let mut source_excerpt: String = chars.by_ref().take(160).collect();
                    if chars.next().is_some() {
                        source_excerpt.push('…');
                    }
                    warnings.push(RenderWarning::DiagramFallback {
                        source_excerpt,
                        error,
                    });
                }
            }
            Block::BlockQuote(inner) | Block::FootnoteDefinition { blocks: inner, .. } => {
                collect_warnings(inner, warnings);
            }
            Block::List(list) => {
                for item in &list.items {
                    collect_warnings(&item.blocks, warnings);
                }
            }
            _ => {}
        }
    }
}
