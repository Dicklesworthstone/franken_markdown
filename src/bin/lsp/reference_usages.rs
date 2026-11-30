//! Document-local reference-label search and highlights from parser evidence.
//!
//! A label owns its normalized lookup key, not its destination. Distinct labels
//! can share a URL or heading without sharing references. Full-reference visible
//! text remains available to the existing destination-navigation provider.

use std::ops::Range;

use franken_markdown::parse::ReferenceLabelForm;

use super::{
    Buffer, Json, LineIndex, MAX_DOCUMENT_BYTES, Parser, Position, number, object, position,
    string,
};

type Failure = (i32, &'static str);
const MAX_SYMBOLS: usize = 8192;
const MAX_RESULTS: usize = 4096;
const MAX_RESULT_URI_BYTES: usize = 1024 * 1024;

fn range(index: &LineIndex, source: &str, span: &Range<usize>) -> Json {
    object([
        ("start", position(index.position(source, span.start))),
        ("end", position(index.position(source, span.end))),
    ])
}

/// None leaves non-label positions to the heading-reference provider. No other
/// opened document can contribute to this document's label namespace.
pub(super) fn request(
    parser: Parser,
    method: &str,
    params: &Json,
    uri: &str,
    buffer: &Buffer,
) -> Result<Option<Json>, Failure> {
    let highlights = method == "textDocument/documentHighlight";
    if !highlights && method != "textDocument/references" {
        return Ok(None);
    }
    if !buffer.synchronized {
        return Err((-32801, "document requires full-text resynchronization"));
    }
    let source = &buffer.text;
    if source.len() > MAX_DOCUMENT_BYTES || uri.len() > 8192 {
        return Err((
            -32803,
            "document exceeds the reference-label search budget",
        ));
    }
    let requested = Position::parse(params.get("position").ok_or((-32602, "missing position"))?)
        .map_err(|reason| (-32602, reason))?;
    let index = LineIndex::new(source);
    let offset = index
        .offset(source, requested)
        .map_err(|reason| (-32602, reason))?;
    let spans = parser.reference_labels(source);
    let mut candidates = spans.iter().filter(|span| {
        span.label
            .as_ref()
            .is_some_and(|range| range.start <= offset && offset <= range.end)
    });
    let Some(selected) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some() {
        return Err((-32803, "reference label selection is ambiguous"));
    }
    if spans.len() > MAX_SYMBOLS {
        return Err((-32803, "reference symbols exceed the search budget"));
    }
    let include_declaration = if highlights {
        true
    } else {
        params
            .get("context")
            .and_then(|context| context.get("includeDeclaration"))
            .and_then(Json::as_bool)
            .ok_or((
                -32602,
                "references requires context.includeDeclaration boolean",
            ))?
    };
    let mut found = Vec::new();
    let mut uri_bytes = 0usize;
    for span in spans.iter().filter(|span| span.key == selected.key) {
        let declaration = span.form == ReferenceLabelForm::Definition;
        if declaration && !include_declaration {
            continue;
        }
        let location = span.label.as_ref().ok_or((
            -32803,
            "reference label has noncontiguous source occurrences; search cannot omit them",
        ))?;
        if source.get(location.clone()).is_none() {
            return Err((-32803, "reference label has an invalid source range"));
        }
        if found.len() >= MAX_RESULTS
            || !highlights && uri.len() > MAX_RESULT_URI_BYTES.saturating_sub(uri_bytes)
        {
            return Err((
                -32803,
                "reference-label results exceed the search budget",
            ));
        }
        let location = range(&index, source, location);
        found.push(if highlights {
            object([
                ("range", location),
                ("kind", number(if declaration { 3 } else { 2 })),
            ])
        } else {
            uri_bytes += uri.len();
            object([("uri", string(uri)), ("range", location)])
        });
    }
    Ok(Some(Json::Array(found)))
}

#[cfg(test)]
#[path = "reference_usages_tests.rs"]
mod tests;
