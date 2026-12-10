//! Portable source-aware rendering, without generated bindings or CLI features.
#![allow(clippy::unwrap_used)]

use franken_markdown::wasm::{WasmRenderOptions, render_html, render_pdf};
use franken_markdown::{HtmlOptions, PdfOptions, render_html_document, render_pdf_document};

#[test]
fn portable_source_punctuation_matches_native_rendering_and_retains_source_findings() {
    let source =
        "\"café\" -- \\\"literal\\\" &quot;entity&quot;\r\n\r\n```text\r\n\"code\" -- ...\r\n";
    let ordinary = render_html(source, &WasmRenderOptions::default()).unwrap();
    let options = WasmRenderOptions::default().with_smart_punctuation(true);
    let html = render_html(source, &options).unwrap();
    let document = franken_markdown::parse::parse_with_smart_punctuation(source, None);
    assert_eq!(
        html.bytes,
        render_html_document(&document, &HtmlOptions::default())
            .unwrap()
            .as_bytes()
    );
    let text = String::from_utf8(html.bytes.clone()).unwrap();
    assert!(text.contains("“café” – \"literal\" \"entity\""));
    assert!(text.contains("\"code\" -- ..."));
    assert_ne!(html.bytes, ordinary.bytes);
    assert_eq!(html.source_len, source.len());
    assert_eq!(html.diagnostics_json(), ordinary.diagnostics_json());
    let diagnostic = html
        .diagnostics
        .iter()
        .find(|item| item.code == Some("unclosed_fence"))
        .unwrap();
    assert_eq!(diagnostic.start, source.find("```text").unwrap());
    assert_eq!(diagnostic.end, source.len());

    let pdf = render_pdf(source, &options).unwrap();
    assert_eq!(
        pdf.bytes,
        render_pdf_document(&document, &PdfOptions::default()).unwrap()
    );
    assert_eq!(pdf.source_len, source.len());
    assert_eq!(
        render_html(source, &options.with_smart_punctuation(false))
            .unwrap()
            .bytes,
        ordinary.bytes
    );
}
