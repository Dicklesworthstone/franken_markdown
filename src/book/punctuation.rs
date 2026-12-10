//! Preserve source-owned chapter targets before canonical book URL rewriting.

use super::{BookChapter, ChapterLinkIndex};
use crate::safe_html::{UrlKind, visit_destinations};
use crate::smart_punctuation::NavigationRemap;

pub(super) fn preserve_navigation(
    chapters: &mut [BookChapter],
    original: Vec<crate::html::HeadingIdentifiers>,
) {
    let index = ChapterLinkIndex::new(
        chapters
            .iter()
            .enumerate()
            .map(|(index, chapter)| (chapter.path.clone(), index))
            .collect(),
    );
    let remaps: Vec<_> = original
        .into_iter()
        .zip(chapters.iter())
        .map(|(old, chapter)| {
            NavigationRemap::new(old, crate::html::heading_identifiers(&chapter.doc))
        })
        .collect();
    for chapter in chapters {
        visit_destinations(&mut chapter.doc.blocks, &mut |destination, kind| {
            let interpreted =
                destination.trim_matches(|ch: char| ch.is_ascii_whitespace() || ch.is_control());
            // Local fragments were rebound by the source transform itself.
            // Explicit paths (including self-links) still name original IDs.
            if kind != UrlKind::Link || interpreted.starts_with(['#', '?']) {
                return;
            }
            let Some((target, suffix)) = index.resolve(&chapter.path, interpreted) else {
                return;
            };
            if let Some(rebound) = remaps[target].destination(&suffix)
                && let Some((prefix, _)) = interpreted.split_once('#')
                && let Some((_, fragment)) = rebound.split_once('#')
            {
                *destination = format!("{prefix}#{fragment}");
            }
        });
    }
}
