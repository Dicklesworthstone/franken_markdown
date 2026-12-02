use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const URI: &str = "file:///docs/references.md";
const REFERENCES: &str = "textDocument/references";
const HIGHLIGHTS: &str = "textDocument/documentHighlight";

fn buffer(source: &str) -> Buffer {
    Buffer {
        text: source.to_string(),
        version: 7,
        synchronized: true,
    }
}

fn params(source: &str, offset: usize, declarations: bool) -> Json {
    object([
        (
            "position",
            position(LineIndex::new(source).position(source, offset)),
        ),
        (
            "context",
            object([("includeDeclaration", Json::Bool(declarations))]),
        ),
    ])
}

fn call(method: &str, marked: &str, declarations: bool) -> Result<(String, Option<Json>), Failure> {
    let offset = marked.find('¦').ok_or((-32602, "missing caret"))?;
    let source = marked.replace('¦', "");
    let result = request(
        Parser::default(),
        method,
        &params(&source, offset, declarations),
        URI,
        &buffer(&source),
    )?;
    Ok((source, result))
}

fn found(
    method: &str,
    marked: &str,
    declarations: bool,
) -> Result<(String, Vec<Json>), Box<dyn std::error::Error>> {
    let (source, result) = call(method, marked, declarations).map_err(|(_, reason)| reason)?;
    let Some(Json::Array(result)) = result else {
        return Err("expected a reference-label result".into());
    };
    Ok((source, result))
}

fn selections(source: &str, result: &[Json]) -> Result<Vec<Range<usize>>, &'static str> {
    let index = LineIndex::new(source);
    result
        .iter()
        .map(|item| {
            let range = item.get("range").ok_or("missing range")?;
            let start = index.offset(
                source,
                Position::parse(range.get("start").ok_or("missing start")?)?,
            )?;
            let end = index.offset(
                source,
                Position::parse(range.get("end").ok_or("missing end")?)?,
            )?;
            Ok(start..end)
        })
        .collect()
}

#[test]
fn every_reference_form_and_image_has_its_own_exact_read_highlight() -> TestResult {
    let marked = "[shown][r¦ef] [ref][] [ref] ![alt][ref] ![ref][] ![ref]\n\n[ref]: /asset\n";
    let (source, all) = found(REFERENCES, marked, true)?;
    let expected: Vec<_> = source
        .match_indices("ref")
        .map(|(start, _)| start..start + 3)
        .collect();
    assert_eq!(selections(&source, &all)?, expected);
    assert!(
        all.iter()
            .all(|item| item.get("uri").and_then(Json::as_str) == Some(URI))
    );
    let (_, uses) = found(REFERENCES, marked, false)?;
    assert_eq!(selections(&source, &uses)?, expected[..6]);
    let (_, highlights) = found(HIGHLIGHTS, marked, false)?;
    assert_eq!(selections(&source, &highlights)?, expected);
    assert_eq!(
        highlights
            .iter()
            .map(|item| item.get("kind").and_then(Json::as_u64))
            .collect::<Vec<_>>(),
        [
            Some(2),
            Some(2),
            Some(2),
            Some(2),
            Some(2),
            Some(2),
            Some(3)
        ]
    );
    assert!(highlights.iter().all(|item| item.get("uri").is_none()));
    let definition = marked.replace('¦', "").replacen("[ref]:", "[r¦ef]:", 1);
    let (_, from_definition) = found(REFERENCES, &definition, true)?;
    assert_eq!(from_definition, all);
    Ok(())
}

#[test]
fn different_keys_sharing_external_urls_or_heading_destinations_stay_separate() -> TestResult {
    for destination in ["https://example.test/guide", "#target"] {
        let marked = format!(
            "[shown][fi¦rst] [other][second] [first][] ![alt][first] [inline]({destination})\n\n# Target\n\n[first]: {destination}\n[second]: {destination}\n"
        );
        let (source, results) = found(REFERENCES, &marked, true)?;
        let expected: Vec<_> = source
            .match_indices("first")
            .map(|(start, _)| start..start + 5)
            .collect();
        assert_eq!(selections(&source, &results)?, expected);
        assert_eq!(results.len(), 4);
        let visible = marked.replace('¦', "").replacen("shown", "sh¦own", 1);
        assert!(
            call(REFERENCES, &visible, false)
                .map_err(|(_, reason)| reason)?
                .1
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn unicode_folding_preserves_original_utf16_ranges_with_bom_astral_text_and_crlf() -> TestResult {
    let (source, results) = found(
        REFERENCES,
        "\u{feff}😀 [shown][Stra¦ße]\r\n\r\n[STRASSE]: /first\r\n[strasse]: /shadow\r\n",
        true,
    )?;
    assert_eq!(results.len(), 3);
    for (result, line, start, end) in [
        (&results[0], 0, 12, 18),
        (&results[1], 2, 1, 8),
        (&results[2], 3, 1, 8),
    ] {
        assert_eq!(
            result.get("range"),
            Some(&object([
                (
                    "start",
                    object([("line", number(line)), ("character", number(start))]),
                ),
                (
                    "end",
                    object([("line", number(line)), ("character", number(end))]),
                ),
            ]))
        );
    }
    assert_eq!(
        selections(&source, &results)?
            .iter()
            .map(|span| &source[span.clone()])
            .collect::<Vec<_>>(),
        ["Straße", "STRASSE", "strasse"]
    );
    let (_, uses) = found(
        REFERENCES,
        "[shown][STRASSE]\n\n[Stra¦ße]: /first\n[strasse]: /shadow\n",
        false,
    )?;
    assert_eq!(uses.len(), 1);
    Ok(())
}

#[test]
fn container_table_dormant_note_and_image_alt_references_keep_exact_original_locations()
-> TestResult {
    let marked = "\u{feff}> [ref]: /asset\r\n>\r\n> 😀 [shown][r¦ef]\r\n\r\n-\t[ref][]\r\n\r\n| Cell |\r\n| --- |\r\n| [ref] |\r\n\r\n[^dormant]: ![ref]\r\n\r\n![outer [ref]](image.png)\r\n";
    let (source, results) = found(REFERENCES, marked, true)?;
    let expected: Vec<_> = source
        .match_indices("ref")
        .map(|(start, _)| start..start + 3)
        .collect();
    assert_eq!(results.len(), 6);
    assert_eq!(selections(&source, &results)?, expected);
    Ok(())
}

#[test]
fn unused_and_shadowed_definitions_follow_include_declaration() -> TestResult {
    let marked = "[un¦used]: /first\n[UNUSED]: /shadow\n";
    assert!(found(REFERENCES, marked, false)?.1.is_empty());
    assert_eq!(found(REFERENCES, marked, true)?.1.len(), 2);
    let (_, highlights) = found(HIGHLIGHTS, marked, false)?;
    assert_eq!(highlights.len(), 2);
    assert!(
        highlights
            .iter()
            .all(|item| item.get("kind").and_then(Json::as_u64) == Some(3))
    );
    Ok(())
}

#[test]
fn literal_unresolved_and_destination_spelling_do_not_become_label_authority() -> TestResult {
    for marked in [
        "\x60[r¦ef]\x60\n\n[ref]: /url",
        "\x60\x60\x60md\n[r¦ef]\n\x60\x60\x60\n\n[ref]: /url",
        "<div>\n[r¦ef]\n</div>\n\n[ref]: /url",
        "$[r¦ef]$\n\n[ref]: /url",
        "\\[r¦ef]\n\n[ref]: /url",
        "[missing¦]",
        "[label](/r¦ef)\n\n[ref]: /url",
        "[ref]: /r¦ef",
    ] {
        assert!(
            call(REFERENCES, marked, true)
                .map_err(|(_, reason)| reason)?
                .1
                .is_none(),
            "{marked}"
        );
    }
    Ok(())
}

#[test]
fn noncontiguous_returned_occurrences_refuse_instead_of_hiding_references() -> TestResult {
    let marked = "> [two\n> words]: /url\n>\n> [shown][two¦ words]";
    assert_eq!(
        found(REFERENCES, marked, false)?.1.len(),
        1,
        "a declaration not requested need not have a location"
    );
    for method in [REFERENCES, HIGHLIGHTS] {
        assert_eq!(
            call(method, marked, true)
                .err()
                .ok_or("expected refusal")?
                .0,
            -32803
        );
        let marked = "[two¦ words]: /url\n\n> [two\n> words][]";
        assert_eq!(
            call(method, marked, false)
                .err()
                .ok_or("expected refusal")?
                .0,
            -32803
        );
    }
    let unrelated = "[r¦ef]\n\n[ref]: /url\n\n> [other\n> key]: /other\n";
    assert_eq!(found(REFERENCES, unrelated, true)?.1.len(), 2);
    Ok(())
}

#[test]
fn invalid_context_and_stale_or_invalid_positions_refuse_without_results() -> TestResult {
    let source = "😀 [ref]\n\n[ref]: /url\n";
    let mut params = params(source, 7, false);
    let Json::Object(fields) = &mut params else {
        return Err("expected params object".into());
    };
    fields.insert(
        "context".to_string(),
        object([("includeDeclaration", string("true"))]),
    );
    assert_eq!(
        request(Parser::default(), REFERENCES, &params, URI, &buffer(source))
            .err()
            .ok_or("expected invalid context")?
            .0,
        -32602
    );
    assert!(
        request(Parser::default(), HIGHLIGHTS, &params, URI, &buffer(source))
            .map_err(|(_, reason)| reason)?
            .is_some(),
        "highlights do not use reference context"
    );
    let mut stale = buffer(source);
    stale.synchronized = false;
    assert_eq!(
        request(Parser::default(), HIGHLIGHTS, &params, URI, &stale)
            .err()
            .ok_or("expected stale refusal")?
            .0,
        -32801
    );
    let Json::Object(fields) = &mut params else {
        return Err("expected params object".into());
    };
    fields.insert(
        "position".to_string(),
        object([("line", number(0)), ("character", number(1))]),
    );
    assert_eq!(
        request(Parser::default(), HIGHLIGHTS, &params, URI, &buffer(source))
            .err()
            .ok_or("expected surrogate refusal")?
            .0,
        -32602
    );
    Ok(())
}

#[test]
fn symbol_result_and_uri_budgets_fail_whole_queries_but_not_unowned_positions() -> TestResult {
    for marked in [
        format!("[r¦ef]\n\n{}", "[ref]: /url\n".repeat(MAX_SYMBOLS)),
        format!(
            "[r¦ef]\n\n{}\n[ref]: /url\n",
            "[ref]\n\n".repeat(MAX_RESULTS)
        ),
    ] {
        assert_eq!(
            call(REFERENCES, &marked, true)
                .err()
                .ok_or("expected budget refusal")?
                .0,
            -32803
        );
    }
    let heading = format!("# Ti¦tle\n\n{}", "[ref]: /url\n".repeat(MAX_SYMBOLS + 1));
    assert!(
        call(REFERENCES, &heading, true)
            .map_err(|(_, reason)| reason)?
            .1
            .is_none()
    );
    let source = format!("{}\n[ref]: /url\n", "[ref]\n\n".repeat(300));
    let uri = format!("file:///{}", "a".repeat(4096));
    let params = params(&source, 2, false);
    assert_eq!(
        request(
            Parser::default(),
            REFERENCES,
            &params,
            &uri,
            &buffer(&source)
        )
        .err()
        .ok_or("expected URI budget refusal")?
        .0,
        -32803
    );
    assert!(
        request(
            Parser::default(),
            HIGHLIGHTS,
            &params,
            &uri,
            &buffer(&source)
        )
        .map_err(|(_, reason)| reason)?
        .is_some()
    );
    Ok(())
}
