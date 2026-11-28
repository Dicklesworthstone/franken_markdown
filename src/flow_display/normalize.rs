//! Shared safe-HTML normalization before Flow projection.
//!
//! Each group keeps one real parser-owned enclosing span. Lowered children may
//! share that envelope, but this never rewrites the parser's provenance tree or
//! claims exact HTML/inline offsets. Source and lowered ASTs are both admitted.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::ast::{Block, Inline};
use crate::span::{SourceSpan, SpannedDocument};

use super::{FlowDisplayError, FlowDisplayLimits, footnotes, limits};

pub(super) type ImageReference = (String, String);

pub(super) struct Group<'a> {
    pub span: SourceSpan,
    pub blocks: Cow<'a, [Block]>,
    pub publication_images: Vec<ImageReference>,
    heading_origins: Option<Vec<Option<usize>>>,
}

pub(super) struct Normalized<'a> {
    pub groups: Vec<Group<'a>>,
    // Pointer identity is used only for lookups while these immutable ASTs
    // remain alive. Addresses are never dereferenced, serialized or sorted.
    native_heading_ids: HashMap<*const Block, String>,
    pub reserved_heading_ids: HashMap<String, usize>,
    pub aliases: crate::anchors::HeadingAliases,
}

impl<'a> Normalized<'a> {
    pub fn new(
        document: &'a SpannedDocument,
        limits: &FlowDisplayLimits,
        profile: Option<crate::Profile>,
    ) -> Result<Self, FlowDisplayError> {
        let mut groups = Vec::with_capacity(document.blocks().len());
        let mut padding = crate::safe_html::LoweringBudget::new(limits.max_ast_nodes);
        let mut nodes = 0;
        let mut image_count = 0;
        let mut image_bytes = 0;
        let mut changed = false;
        for original in document.blocks() {
            let source_blocks = std::slice::from_ref(&original.node);
            // Promote extended-profile page-break comments before the shared
            // lowerer removes ordinary comments. CommonMark comments stay inert.
            let authored = crate::apply_profile_to_blocks(source_blocks, profile);
            let (blocks, heading_origins) = match authored {
                Cow::Borrowed(blocks) => {
                    crate::safe_html::lower_blocks_bounded(blocks, &mut padding)
                }
                Cow::Owned(blocks) => crate::safe_html::lower_blocks_bounded(&blocks, &mut padding)
                    .map(|(lowered, origins)| (Cow::Owned(lowered.into_owned()), origins)),
            }
            .map_err(|()| {
                FlowDisplayError::BudgetExceeded("HTML table padding cells".to_owned())
            })?;
            limits::audit_blocks(blocks.iter(), limits, &mut nodes)?;
            let publication_images = if matches!(blocks, Cow::Owned(_)) {
                changed = true;
                missing_images(
                    source_blocks,
                    &blocks,
                    limits,
                    &mut image_count,
                    &mut image_bytes,
                )?
            } else {
                Vec::new()
            };
            groups.push(Group {
                span: original.span,
                blocks,
                publication_images,
                heading_origins,
            });
        }
        let mut normalized = Self {
            groups,
            native_heading_ids: HashMap::new(),
            reserved_heading_ids: HashMap::new(),
            aliases: crate::anchors::HeadingAliases::default(),
        };
        if changed {
            normalized.preserve_heading_identity(document, limits)?;
        }
        Ok(normalized)
    }

    pub fn blocks(&self) -> impl DoubleEndedIterator<Item = (&Block, SourceSpan)> + Clone {
        self.groups
            .iter()
            .flat_map(|group| group.blocks.iter().map(move |block| (block, group.span)))
    }

    pub fn has_native_heading_ids(&self) -> bool {
        !self.native_heading_ids.is_empty()
    }

    pub fn native_heading_id(&self, block: &Block) -> Option<&str> {
        self.native_heading_ids
            .get(&std::ptr::from_ref(block))
            .map(String::as_str)
    }

    fn preserve_heading_identity(
        &mut self,
        document: &'a SpannedDocument,
        limits: &FlowDisplayLimits,
    ) -> Result<(), FlowDisplayError> {
        let notes = footnotes::Footnotes::new(document);
        let mut native = HashMap::<*const Block, String>::new();
        let mut id_bytes = 0usize;
        let mut heading_count = 0usize;
        let mut assign = |block: &Block| -> Result<(), FlowDisplayError> {
            let Block::Heading { inlines, .. } = block else {
                return Ok(());
            };
            heading_count = heading_count
                .checked_add(1)
                .filter(|count| *count <= limits.max_output_blocks)
                .ok_or_else(|| {
                    FlowDisplayError::BudgetExceeded("heading output blocks".to_owned())
                })?;
            let id = heading_id(inlines, &mut self.reserved_heading_ids);
            id_bytes = id_bytes
                .checked_add(id.len())
                .filter(|bytes| *bytes <= limits.max_output_bytes)
                .ok_or_else(|| {
                    FlowDisplayError::BudgetExceeded("heading identity bytes".to_owned())
                })?;
            self.aliases.heading(inlines, &id);
            native.insert(std::ptr::from_ref(block), id);
            Ok(())
        };
        // Match Flow's existing body-then-numbered-notes heading order.
        for block in document.blocks() {
            visit_headings(std::slice::from_ref(&block.node), false, &mut assign)?;
        }
        for &index in notes.order() {
            visit_headings(notes.note(index).blocks, false, &mut assign)?;
        }
        for (alias, _) in self.aliases.entries() {
            self.reserved_heading_ids
                .entry(alias.to_owned())
                .or_insert(1);
        }
        for (source, group) in document.blocks().iter().zip(&self.groups) {
            let mut originals = Vec::new();
            visit_headings(std::slice::from_ref(&source.node), true, &mut |block| {
                originals.push(std::ptr::from_ref(block));
                Ok(())
            })?;
            let mut ordinal = 0usize;
            visit_headings(&group.blocks, true, &mut |block| {
                let source_ordinal = group
                    .heading_origins
                    .as_ref()
                    .map_or(Some(ordinal), |origins| {
                        origins.get(ordinal).copied().flatten()
                    });
                ordinal += 1;
                if let Some(id) = source_ordinal
                    .and_then(|index| originals.get(index))
                    .and_then(|pointer| native.get(pointer))
                {
                    self.native_heading_ids
                        .insert(std::ptr::from_ref(block), id.clone());
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// Allocate a canonical heading ID under the existing Flow collision rules.
pub(super) fn heading_id(inlines: &[Inline], slugs: &mut HashMap<String, usize>) -> String {
    let mut base = crate::html::slug_inlines(inlines);
    if base.is_empty() {
        base.push_str("section");
    }
    let mut suffix = slugs.get(&base).copied().unwrap_or(1);
    let id = loop {
        let candidate = if suffix == 1 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        suffix += 1;
        if !slugs.contains_key(&candidate) {
            break candidate;
        }
    };
    slugs.insert(id.clone(), 1);
    slugs.insert(base, suffix);
    id
}

fn visit_headings(
    blocks: &[Block],
    definitions: bool,
    visit: &mut impl FnMut(&Block) -> Result<(), FlowDisplayError>,
) -> Result<(), FlowDisplayError> {
    let mut stack: Vec<_> = blocks.iter().rev().collect();
    while let Some(block) = stack.pop() {
        match block {
            Block::Heading { .. } => visit(block)?,
            Block::BlockQuote(children) => stack.extend(children.iter().rev()),
            Block::FootnoteDefinition { blocks, .. } if definitions => {
                stack.extend(blocks.iter().rev());
            }
            Block::List(list) => {
                for item in list.items.iter().rev() {
                    stack.extend(item.blocks.iter().rev());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Keep images erased by native code/pre lowering available to authorized
/// publication. Match occurrences, not only destinations, so repeated images
/// neither disappear nor acquire duplicate grants when they become paintable.
fn missing_images(
    original: &[Block],
    lowered: &[Block],
    limits: &FlowDisplayLimits,
    count: &mut usize,
    bytes: &mut usize,
) -> Result<Vec<ImageReference>, FlowDisplayError> {
    let mut source = Vec::new();
    visit_images(original, &mut |destination, alt| {
        *count = count
            .checked_add(1)
            .filter(|count| *count <= limits.max_asset_requests)
            .ok_or_else(|| FlowDisplayError::BudgetExceeded("HTML asset requests".to_owned()))?;
        *bytes = destination
            .len()
            .checked_add(alt.len())
            .and_then(|added| bytes.checked_add(added))
            .filter(|bytes| *bytes <= limits.max_output_bytes)
            .ok_or_else(|| {
                FlowDisplayError::BudgetExceeded("HTML asset inventory bytes".to_owned())
            })?;
        source.push((destination.to_owned(), alt.to_owned()));
        Ok(())
    })?;
    if source.is_empty() {
        return Ok(source);
    }
    // Two-level maps allow borrowed str lookups for transformed occurrences.
    let mut missing = HashMap::<String, HashMap<String, usize>>::new();
    for (destination, alt) in &source {
        *missing
            .entry(destination.clone())
            .or_default()
            .entry(alt.clone())
            .or_default() += 1;
    }
    visit_images(lowered, &mut |destination, alt| {
        if let Some(count) = missing
            .get_mut(destination)
            .and_then(|alts| alts.get_mut(alt))
        {
            *count = count.saturating_sub(1);
        }
        Ok(())
    })?;
    source.retain(|(destination, alt)| {
        let Some(count) = missing
            .get_mut(destination)
            .and_then(|alts| alts.get_mut(alt))
        else {
            return false;
        };
        if *count == 0 {
            false
        } else {
            *count -= 1;
            true
        }
    });
    Ok(source)
}

enum ImageNode<'a> {
    Block(&'a Block),
    Inline(&'a Inline),
}

fn visit_images(
    blocks: &[Block],
    visit: &mut impl FnMut(&str, &str) -> Result<(), FlowDisplayError>,
) -> Result<(), FlowDisplayError> {
    let mut stack: Vec<_> = blocks.iter().rev().map(ImageNode::Block).collect();
    while let Some(node) = stack.pop() {
        match node {
            ImageNode::Block(block) => match block {
                Block::Paragraph(inlines) | Block::Heading { inlines, .. } => {
                    stack.extend(inlines.iter().rev().map(ImageNode::Inline));
                }
                Block::BlockQuote(children)
                | Block::FootnoteDefinition {
                    blocks: children, ..
                } => {
                    stack.extend(children.iter().rev().map(ImageNode::Block));
                }
                Block::List(list) => {
                    for item in list.items.iter().rev() {
                        stack.extend(item.blocks.iter().rev().map(ImageNode::Block));
                    }
                }
                Block::Table(table) => {
                    for row in std::iter::once(&table.head).chain(&table.rows).rev() {
                        for cell in row.iter().rev() {
                            stack.extend(cell.iter().rev().map(ImageNode::Inline));
                        }
                    }
                }
                Block::DefinitionList(items) => {
                    for item in items.iter().rev() {
                        for inlines in item.terms.iter().chain(&item.definitions).rev() {
                            stack.extend(inlines.iter().rev().map(ImageNode::Inline));
                        }
                    }
                }
                Block::HtmlBlock(raw) => {
                    for (destination, alt) in crate::safe_html::image_references(raw) {
                        visit(&destination, &alt)?;
                    }
                }
                _ => {}
            },
            ImageNode::Inline(inline) => match inline {
                Inline::Image { dest, alt, .. } => visit(dest, alt)?,
                Inline::Html(raw) => {
                    for (destination, alt) in crate::safe_html::image_references(raw) {
                        visit(&destination, &alt)?;
                    }
                }
                Inline::Emphasis(children)
                | Inline::Strong(children)
                | Inline::Strikethrough(children)
                | Inline::Link {
                    content: children, ..
                } => {
                    stack.extend(children.iter().rev().map(ImageNode::Inline));
                }
                _ => {}
            },
        }
    }
    Ok(())
}
