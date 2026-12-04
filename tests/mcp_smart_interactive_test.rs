//! Public MCP admission must reject editable HTML that would lose its transform.
#![cfg(feature = "mcp")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::mcp::{ERROR_INVALID_OPTIONS, JsonValue, handle_tool_call, parse_json};
use std::collections::BTreeMap;

fn call(tool: &str, arguments: JsonValue) -> Result<JsonValue, (i32, String, &'static str)> {
    handle_tool_call(
        Some(&JsonValue::Object(BTreeMap::from([
            ("name".into(), JsonValue::String(tool.into())),
            ("arguments".into(), arguments),
        ]))),
        1024 * 1024,
    )
}

#[test]
fn source_and_file_exports_refuse_before_input_or_asset_admission() {
    for (tool, arguments) in [
        (
            "fmd.render_html",
            r#"{"markdown":"He said \"yes\"---again...","interactiveHtml":true,"smartPunctuation":true,"images":[{"destination":"missing","base64":"not-base64"}]}"#,
        ),
        (
            "fmd.render_file",
            r#"{"path":"missing-source.md","to":"html","interactiveHtml":true,"smartPunctuation":true}"#,
        ),
        (
            "fmd.render_file",
            r#"{"path":"missing-source.md","to":"both","out":"never-written.html","interactiveHtml":true,"smartPunctuation":true}"#,
        ),
    ] {
        let error = call(tool, parse_json(arguments).unwrap()).unwrap_err();
        assert_eq!(error.0, ERROR_INVALID_OPTIONS, "{error:?}");
        assert_eq!(error.2, "smart_punctuation_incompatible");
        assert!(error.1.contains("interactiveHtml=false"));
        assert!(error.1.contains("smartPunctuation=false"));
    }
}

#[test]
fn false_transform_and_static_smart_html_keep_their_existing_behavior() {
    for (smart, interactive) in [(false, true), (true, false)] {
        let result = call(
            "fmd.render_html",
            JsonValue::Object(BTreeMap::from([
                (
                    "markdown".into(),
                    JsonValue::String("He said \"yes\"---again...".into()),
                ),
                ("smartPunctuation".into(), JsonValue::Bool(smart)),
                ("interactiveHtml".into(), JsonValue::Bool(interactive)),
            ])),
        )
        .unwrap();
        assert_eq!(result.get("isError"), Some(&JsonValue::Bool(false)));
        let JsonValue::Array(contents) = result.get("content").unwrap() else {
            panic!("expected content array");
        };
        let html = contents[0].get("text").unwrap().as_str().unwrap();
        assert_eq!(html.contains("id=\"fmd-editor\""), interactive);
        if smart {
            assert!(html.contains("He said “yes”—again…"), "{html}");
        } else {
            assert!(html.contains("---again..."));
        }
    }
}
