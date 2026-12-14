use franken_markdown::{
    DocumentSourceMap, SourceMapError, SourceSpan, TextSelectionRange, parse_markdown_spanned,
};

fn source_map(source: &str) -> Result<DocumentSourceMap, SourceMapError> {
    DocumentSourceMap::from_spanned_document(&parse_markdown_spanned(source), source)
}

#[test]
fn copy_operations_reject_partial_unicode_characters() -> Result<(), SourceMapError> {
    let source = "A café 😀 fin\n";
    let map = source_map(source)?;
    let rendered = map.rendered_text();

    for offset in 0..=rendered.len() {
        if rendered.is_char_boundary(offset) {
            continue;
        }
        for range in [
            TextSelectionRange::new(0, offset),
            TextSelectionRange::new(offset, rendered.len()),
            TextSelectionRange::new(offset, offset),
        ] {
            let expected = SourceMapError::InvalidSelectionRange {
                start: range.start,
                end: range.end,
                max: rendered.len(),
            };
            assert_eq!(map.copy_rendered_text(range), Err(expected.clone()));
            assert_eq!(
                map.copy_enclosing_source(range, source),
                Err(expected.clone())
            );
            assert_eq!(
                map.copy_enclosing_block(range, source),
                Err(expected.clone())
            );
            assert_eq!(map.copy_exact_source_ranges(range), Err(expected.clone()));
            assert_eq!(
                map.copy_exact_source_slices(range, source),
                Err(expected.clone())
            );
            assert_eq!(
                map.reject_invented_contiguous(range, SourceSpan::new(0, source.len())),
                Err(expected)
            );
        }
    }
    Ok(())
}

#[test]
fn rendered_copy_accepts_every_complete_unicode_slice() -> Result<(), SourceMapError> {
    let source = "café 😀\n";
    let map = source_map(source)?;
    let rendered = map.rendered_text();
    let boundaries: Vec<_> = (0..=rendered.len())
        .filter(|&offset| rendered.is_char_boundary(offset))
        .collect();

    for &start in &boundaries {
        for &end in boundaries.iter().filter(|&&end| end >= start) {
            assert_eq!(
                map.copy_rendered_text(TextSelectionRange::new(start, end))?,
                rendered[start..end]
            );
        }
    }
    for range in [
        TextSelectionRange::new(1, 0),
        TextSelectionRange::new(0, rendered.len() + 1),
        TextSelectionRange::new(usize::MAX, usize::MAX),
    ] {
        assert_eq!(
            map.copy_rendered_text(range),
            Err(SourceMapError::InvalidSelectionRange {
                start: range.start,
                end: range.end,
                max: rendered.len(),
            })
        );
    }
    Ok(())
}

#[test]
fn exact_copy_clips_every_complete_unicode_slice_of_an_emphasized_run() -> Result<(), SourceMapError>
{
    let literal = "café 🍎 fin_";
    let source = format!("**{literal}**");
    let map = source_map(&source)?;
    assert_eq!(map.rendered_text(), format!("{literal}\n\n"));
    for (start, _) in literal.char_indices() {
        assert_eq!(map.sync_source_to_rendered(start + 2), Some(start));
        assert_eq!(map.sync_rendered_to_source(start), Some(start + 2));
        for (offset, ch) in literal[start..].char_indices() {
            let end = start + offset + ch.len_utf8();
            let selection = TextSelectionRange::new(start, end);
            let ranges = map.copy_exact_source_ranges(selection)?;
            assert_eq!(ranges.len(), 1);
            assert_eq!(ranges[0].span, SourceSpan::new(start + 2, end + 2));
            assert_eq!(
                map.copy_exact_source_slices(selection, &source)?,
                [&literal[start..end]]
            );
            assert_eq!(map.copy_enclosing_block(selection, &source)?, source);
        }
    }
    Ok(())
}

#[test]
fn partial_copy_respects_disjoint_styles_and_indivisible_entities() -> Result<(), SourceMapError> {
    let source = "αβ**café_**&fjlig;🌍fin";
    let map = source_map(source)?;
    assert_eq!(map.rendered_text(), "αβcafé_fj🌍fin\n\n");
    let selection = TextSelectionRange::new("α".len(), "αβcafé_fj🌍f".len());
    assert_eq!(
        map.copy_exact_source_slices(selection, source)?,
        ["β", "café_", "&fjlig;", "🌍f"]
    );
    let rendered = "αβcafé_".len();
    let original = "αβ**café_**".len();
    for offset in 0..2 {
        let single = TextSelectionRange::new(rendered + offset, rendered + offset + 1);
        assert_eq!(map.copy_exact_source_slices(single, source)?, ["&fjlig;"]);
        assert_eq!(
            map.sync_rendered_to_source(rendered + offset),
            Some(original)
        );
    }
    for offset in 0.."&fjlig;".len() {
        assert_eq!(
            map.sync_source_to_rendered(original + offset),
            Some(rendered)
        );
    }
    let source = "a&copy;b";
    let map = source_map(source)?;
    for offset in 1..="&copy;".len() {
        assert_eq!(map.sync_source_to_rendered(offset), Some(1));
    }
    // A structural translation is atomic even if its byte count matches.
    let source = "***";
    let map = source_map(source)?;
    assert_eq!(
        map.copy_exact_source_slices(TextSelectionRange::new(1, 2), source)?,
        ["***"]
    );
    Ok(())
}

#[test]
fn caret_copy_returns_the_enclosing_markdown_block() -> Result<(), SourceMapError> {
    let source = "Before\n\nA *styled* paragraph.\n\nAfter\n";
    let document = parse_markdown_spanned(source);
    let map = DocumentSourceMap::from_spanned_document(&document, source)?;
    let expected =
        document.blocks[1]
            .span
            .slice(source)
            .ok_or(SourceMapError::SourceOutOfBounds {
                offset: document.blocks[1].span.end,
                source_len: source.len(),
            })?;
    let offset =
        map.rendered_text()
            .find("styled")
            .ok_or(SourceMapError::InvalidSelectionRange {
                start: 0,
                end: 0,
                max: map.rendered_len(),
            })?;
    for position in offset..offset + "styled".len() {
        let caret = TextSelectionRange::new(position, position);
        assert_eq!(map.copy_enclosing_block(caret, source)?, expected);
        assert_eq!(map.copy_enclosing_source(caret, source)?, expected);
        assert_eq!(map.copy_exact_source_ranges(caret)?, Vec::new());
        assert_eq!(
            map.copy_exact_source_slices(caret, source)?,
            Vec::<&str>::new()
        );
        assert_eq!(map.copy_rendered_text(caret)?, "");
    }
    Ok(())
}
