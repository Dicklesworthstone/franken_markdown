//! Exercise the public browser ABI against the production parser and verifier.
//! This integration target does not compile the library's unit-test modules.
#![cfg(feature = "wasm-bindgen")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use franken_markdown::parse::parse_with_smart_punctuation;
use franken_markdown::verify::{self, VerifyFinding};
use franken_markdown::wasm_abi::{verify_pdf_configured, verify_pdf_configured_source};
use franken_markdown::{PdfOptions, Profile};

const SOURCE: &str = concat!(
    "# A--B\r\n\r\n# AB\r\n\r\n",
    "[first](#a-b) [second](#ab).\r\n\r\n",
    "\"Quoted\" -- It's ready...\r\n\r\n",
    "Literal \\\"escaped\\\" &quot;entity&quot; &#45;&#45;.\r\n\r\n",
    "`\"code\" -- ...`\r\n\r\n",
    "Term\r\n: \"definition\" -- ...\r\n",
);

fn source_report(source: &str, profile: Option<Profile>, smart: bool) -> String {
    verify_pdf_configured_source(
        source,
        None,
        None,
        None,
        None,
        None,
        false,
        false,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        None,
        false,
        None,
        None,
        false,
        None,
        None,
        false,
        Vec::new(),
        Vec::new(),
        false,
        false,
        false,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        profile.map(|value| value.as_str().to_owned()),
        None,
        smart,
    )
    .expect("valid source-aware verification must succeed")
}

fn legacy_report(source: &str, profile: Option<Profile>) -> String {
    verify_pdf_configured(
        source,
        None,
        None,
        None,
        None,
        None,
        false,
        false,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        None,
        false,
        None,
        None,
        false,
        None,
        None,
        false,
        Vec::new(),
        Vec::new(),
        false,
        false,
        false,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        profile.map(|value| value.as_str().to_owned()),
    )
    .expect("valid legacy verification must succeed")
}

fn canonical_report(json: &str) -> String {
    let body = json
        .strip_suffix(r#","smartPunctuation":true}"#)
        .expect("enabled source policy must have a native acknowledgment");
    format!("{body}}}")
}

#[test]
fn source_abi_matches_native_text_navigation_and_authoring_profiles() {
    let mut reports = Vec::new();
    for profile in [None, Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus)] {
        let document = parse_with_smart_punctuation(SOURCE, profile);
        let options = PdfOptions {
            profile,
            ..PdfOptions::default()
        };
        let expected = verify::verify_pdf_result(&document, &options).unwrap();
        let actual = source_report(SOURCE, profile, true);
        let canonical = canonical_report(&actual);
        assert_eq!(canonical, verify::to_json(&expected), "{profile:?}");
        assert!(expected.anchors_resolved >= 2);
        assert!(expected.anchors_unresolved.is_empty());
        let text = expected
            .pages
            .iter()
            .flat_map(|page| &page.runs)
            .map(|run| run.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("A–B"), "{text}");
        assert!(text.contains("“Quoted” – It’s ready…"), "{text}");
        assert!(text.contains(r#""escaped" "entity" --"#), "{text}");
        assert!(text.contains(r#""code" -- ..."#), "{text}");
        reports.push(canonical);
    }
    assert_ne!(
        reports[1], reports[2],
        "the definition-list fixture must distinguish the selected grammars"
    );
}

#[test]
fn disabled_source_abi_preserves_legacy_report_bytes() {
    for profile in [None, Some(Profile::CommonMarkGfm), Some(Profile::GfmPlus)] {
        let actual = source_report(SOURCE, profile, false);
        assert_eq!(actual, legacy_report(SOURCE, profile), "{profile:?}");
        let document = franken_markdown::parse_markdown_with_profile(SOURCE, profile);
        let expected = verify::verify_pdf_result(
            &document,
            &PdfOptions {
                profile,
                ..PdfOptions::default()
            },
        )
        .unwrap();
        assert_eq!(actual, verify::to_json(&expected));
        assert!(!actual.contains("\"smartPunctuation\""));
        assert_ne!(
            actual,
            canonical_report(&source_report(SOURCE, profile, true))
        );
    }
}

#[test]
fn source_abi_retains_original_bom_crlf_diagnostics_and_canonical_digest() {
    let source = concat!(
        "\u{feff}# \"Café\" --\r\n\r\n",
        "\"Ready\" -- ...\r\n\r\n",
        "```text\r\nliteral -- \"code\"\r\n",
    );
    let profile = Some(Profile::CommonMarkGfm);
    let parsed = franken_markdown::parse_markdown_spanned_with_profile(source, profile);
    assert_eq!(parsed.diagnostics.len(), 1);
    let diagnostic = &parsed.diagnostics[0];
    assert_eq!(diagnostic.code, "unclosed_fence");
    assert_eq!(diagnostic.span.start, source.find("```text").unwrap());
    assert_eq!(diagnostic.span.end, source.len());
    let document = parse_with_smart_punctuation(source, profile);
    let base = verify::verify_pdf_result(
        &document,
        &PdfOptions {
            profile,
            ..PdfOptions::default()
        },
    )
    .unwrap();
    let original_digest = base.digest;
    let expected = verify::with_extra_findings(
        base,
        vec![VerifyFinding {
            code: diagnostic.code,
            detail: format!(
                "{} (source bytes {}..{})",
                diagnostic.message, diagnostic.span.start, diagnostic.span.end
            ),
        }],
    );
    assert_ne!(expected.digest, original_digest);
    assert_eq!(
        canonical_report(&source_report(source, profile, true)),
        verify::to_json(&expected),
        "native source diagnostics must participate in the canonical digest"
    );
}
