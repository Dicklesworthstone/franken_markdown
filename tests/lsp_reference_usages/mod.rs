//! Reference-label identity through the real Content-Length framed server.

use super::{Json, TestResult, array, session};

const URI: &str = "file:///reference-usages/source.md";
const OTHER: &str = "file:///reference-usages/other.md";

fn object<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn text(value: &str) -> Json {
    Json::String(value.to_string())
}

fn number(value: usize) -> Json {
    Json::Number(value as f64)
}

fn field(mut value: Json, key: &str, item: Json) -> Json {
    let Json::Object(fields) = &mut value else {
        panic!("expected object");
    };
    fields.insert(key.to_string(), item);
    value
}

fn request(id: usize, method: &str, params: Json) -> Json {
    object([
        ("jsonrpc", text("2.0")),
        ("id", number(id)),
        ("method", text(method)),
        ("params", params),
    ])
}

fn notification(method: &str, params: Json) -> Json {
    object([
        ("jsonrpc", text("2.0")),
        ("method", text(method)),
        ("params", params),
    ])
}

fn initialize(profile: Option<&str>) -> Json {
    let mut params = object([("capabilities", object([]))]);
    if let Some(profile) = profile {
        params = field(
            params,
            "initializationOptions",
            object([("profile", text(profile))]),
        );
    }
    request(1, "initialize", params)
}

fn document(uri: &str) -> Json {
    object([("textDocument", object([("uri", text(uri))]))])
}

fn open(uri: &str, source: &str, version: usize) -> Json {
    notification(
        "textDocument/didOpen",
        object([(
            "textDocument",
            object([
                ("uri", text(uri)),
                ("languageId", text("markdown")),
                ("text", text(source)),
                ("version", number(version)),
            ]),
        )]),
    )
}

fn change(uri: &str, version: usize, changes: Vec<Json>) -> Json {
    notification(
        "textDocument/didChange",
        object([
            (
                "textDocument",
                object([("uri", text(uri)), ("version", number(version))]),
            ),
            ("contentChanges", Json::Array(changes)),
        ]),
    )
}

fn replace(uri: &str, source: &str, version: usize) -> Json {
    change(uri, version, vec![object([("text", text(source))])])
}

fn invalidate(uri: &str, version: usize) -> Json {
    let bad = object([("line", number(999)), ("character", number(0))]);
    change(
        uri,
        version,
        vec![object([
            ("range", object([("start", bad.clone()), ("end", bad)])),
            ("text", text("rejected")),
        ])],
    )
}

fn at(uri: &str, source: &str, marker: &str, within: usize) -> Json {
    let offset = source.find(marker).expect("source marker") + within;
    let before = &source[..offset];
    let line = before.bytes().filter(|&byte| byte == b'\n').count();
    let column = before
        .rsplit_once('\n')
        .map_or(before, |(_, tail)| tail)
        .encode_utf16()
        .count();
    field(
        document(uri),
        "position",
        object([("line", number(line)), ("character", number(column))]),
    )
}

fn refs(params: Json, declarations: bool) -> Json {
    field(
        params,
        "context",
        object([("includeDeclaration", Json::Bool(declarations))]),
    )
}

fn run(mut messages: Vec<Json>) -> Result<Vec<Json>, Box<dyn std::error::Error>> {
    messages.push(request(90_000, "shutdown", Json::Null));
    messages.push(notification("exit", Json::Null));
    let encoded: Vec<_> = messages.iter().map(Json::to_json_string).collect();
    let (status, replies) = session(&encoded.iter().map(String::as_str).collect::<Vec<_>>())?;
    assert!(status.success(), "server status: {status}");
    Ok(replies)
}

fn reply(replies: &[Json], id: usize) -> &Json {
    replies
        .iter()
        .find(|reply| reply.get("id").and_then(Json::as_u64) == Some(id as u64))
        .expect("response ID")
}

fn result(replies: &[Json], id: usize) -> &Json {
    let reply = reply(replies, id);
    reply
        .get("result")
        .unwrap_or_else(|| panic!("request {id}: {}", reply.to_json_string()))
}

fn error_code(replies: &[Json], id: usize) -> i32 {
    let reply = reply(replies, id);
    assert!(reply.get("result").is_none());
    reply
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Json::as_f64)
        .expect("error code") as i32
}

#[test]
fn real_reference_groups_are_local_normalized_labels_with_exact_read_write_ranges() -> TestResult {
    let source = "😀 [shown][Straße] [STRASSE][] ![alt][strasse] [other][different]\r\n\r\n[Straße]: https://example.test/shared\r\n[STRASSE]: /shadow\r\n[different]: https://example.test/shared\r\n";
    let selected = at(URI, source, "[Straße]", 3);
    let replies = run(vec![
        initialize(None),
        open(URI, source, 7),
        open(OTHER, "[STRASSE]\n\n[strasse]: /unrelated\n", 1),
        invalidate(OTHER, 2),
        request(2, "textDocument/references", refs(selected.clone(), false)),
        request(3, "textDocument/references", refs(selected.clone(), true)),
        request(4, "textDocument/documentHighlight", selected.clone()),
        request(
            5,
            "textDocument/references",
            refs(at(URI, source, "[Straße]:", 3), true),
        ),
        request(6, "textDocument/references", refs(selected, false)),
    ])?;
    assert_eq!(array(result(&replies, 2)).len(), 3);
    assert_eq!(array(result(&replies, 3)).len(), 5);
    assert_eq!(result(&replies, 3), result(&replies, 5));
    assert_eq!(result(&replies, 2), result(&replies, 6));
    assert!(
        array(result(&replies, 3))
            .iter()
            .all(|item| { item.get("uri").and_then(Json::as_str) == Some(URI) })
    );
    let first = &array(result(&replies, 2))[0];
    assert_eq!(
        first.get("range"),
        Some(&object([
            (
                "start",
                object([("line", number(0)), ("character", number(11))])
            ),
            (
                "end",
                object([("line", number(0)), ("character", number(17))])
            ),
        ]))
    );
    let highlights = array(result(&replies, 4));
    assert_eq!(
        highlights
            .iter()
            .map(|item| item.get("kind").and_then(Json::as_u64))
            .collect::<Vec<_>>(),
        [Some(2), Some(2), Some(2), Some(3), Some(3)]
    );
    assert_eq!(
        highlights
            .iter()
            .map(|item| item.get("range"))
            .collect::<Vec<_>>(),
        array(result(&replies, 3))
            .iter()
            .map(|item| item.get("range"))
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn real_label_search_keeps_heading_reference_and_definition_navigation_intact() -> TestResult {
    let source = "# Target\n\n[alpha][first]\n\n[beta][second]\n\n[direct](#target)\n\n[first]: #target\n[second]: #target\n";
    let first = at(URI, source, "[first]", 3);
    let heading = at(URI, source, "# Target", 4);
    let replies = run(vec![
        initialize(Some("commonmark-gfm")),
        open(URI, source, 1),
        request(2, "textDocument/references", refs(first.clone(), false)),
        request(3, "textDocument/references", refs(heading.clone(), false)),
        request(
            4,
            "textDocument/references",
            refs(at(URI, source, "alpha", 2), false),
        ),
        request(5, "textDocument/definition", first),
        request(6, "textDocument/documentHighlight", heading),
        request(7, "textDocument/definition", at(URI, source, "[second]", 3)),
    ])?;
    assert_eq!(array(result(&replies, 2)).len(), 1);
    assert_eq!(array(result(&replies, 3)).len(), 3);
    assert_eq!(result(&replies, 3), result(&replies, 4));
    assert_eq!(result(&replies, 5), result(&replies, 7));
    let target = result(&replies, 5);
    assert_eq!(target.get("uri").and_then(Json::as_str), Some(URI));
    assert_eq!(
        target
            .get("range")
            .and_then(|range| range.get("start"))
            .and_then(|start| start.get("line"))
            .and_then(Json::as_u64),
        Some(0)
    );
    assert_eq!(array(result(&replies, 6)).len(), 4);
    Ok(())
}

#[test]
fn real_reference_inventory_obeys_the_selected_authoring_grammar() -> TestResult {
    let source = "😀 \x60[ref]\r\n: literal\x60\r\n\r\n[ref]: /target\r\n";
    for (profile, uses) in [
        (None, 1),
        (Some("gfm-plus"), 1),
        (Some("commonmark-gfm"), 0),
    ] {
        let definition = at(URI, source, "[ref]:", 2);
        let replies = run(vec![
            initialize(profile),
            open(URI, source, 1),
            request(
                2,
                "textDocument/references",
                refs(definition.clone(), false),
            ),
            request(3, "textDocument/documentHighlight", definition),
        ])?;
        assert_eq!(array(result(&replies, 2)).len(), uses, "{profile:?}");
        assert_eq!(array(result(&replies, 3)).len(), uses + 1, "{profile:?}");
        assert_eq!(
            array(result(&replies, 3))
                .last()
                .and_then(|item| item.get("kind"))
                .and_then(Json::as_u64),
            Some(3)
        );
    }
    Ok(())
}

#[test]
fn real_reference_queries_follow_edits_recovery_close_and_invalid_request_isolation() -> TestResult
{
    let initial = "[guide] [guide][]\n\n[guide]: /old\n";
    let changed = "[guide]\n\n[guide]: /new\n";
    let recovered = "![guide]\r\n\r\n[guide]: /new\r\n";
    let invalid = field(
        at(URI, initial, "[guide]", 2),
        "context",
        object([("includeDeclaration", text("false"))]),
    );
    let replies = run(vec![
        initialize(None),
        open(URI, initial, 1),
        request(
            2,
            "textDocument/references",
            refs(at(URI, initial, "[guide]", 2), false),
        ),
        request(3, "textDocument/references", invalid),
        request(
            4,
            "textDocument/references",
            refs(at(URI, initial, "[guide]", 2), false),
        ),
        replace(URI, changed, 2),
        request(
            5,
            "textDocument/references",
            refs(at(URI, changed, "[guide]", 2), false),
        ),
        invalidate(URI, 3),
        request(
            6,
            "textDocument/references",
            refs(at(URI, changed, "[guide]", 2), false),
        ),
        replace(URI, recovered, 4),
        request(
            7,
            "textDocument/references",
            refs(at(URI, recovered, "[guide]", 2), false),
        ),
        request(
            8,
            "textDocument/documentHighlight",
            at(URI, recovered, "[guide]", 2),
        ),
        notification("textDocument/didClose", document(URI)),
        request(
            9,
            "textDocument/references",
            refs(at(URI, recovered, "[guide]", 2), false),
        ),
    ])?;
    assert_eq!(array(result(&replies, 2)).len(), 2);
    assert_eq!(result(&replies, 2), result(&replies, 4));
    assert_eq!(error_code(&replies, 3), -32602);
    assert_eq!(array(result(&replies, 5)).len(), 1);
    assert_eq!(error_code(&replies, 6), -32801);
    assert_eq!(array(result(&replies, 7)).len(), 1);
    assert_eq!(array(result(&replies, 8)).len(), 2);
    assert_eq!(error_code(&replies, 9), -32602);
    Ok(())
}
