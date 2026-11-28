//! Untrusted raw HTML entity candidates stay bounded without losing text,
//! attribute destinations, or the semantics shared by published formats.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use franken_markdown::svg::{SvgOptions, render_svg_with_diagnostics};
use franken_markdown::{
    Block, Document, HtmlOptions, Inline, PdfOptions, parse_markdown, render_html,
    render_pdf_document, safe_html,
};

fn paragraph(text: &str) -> Document {
    Document {
        blocks: vec![Block::Paragraph(vec![Inline::Text(text.to_owned())])],
    }
}

#[test]
fn long_ampersand_runs_survive_html_and_native_lowering() {
    let content = format!("café {} tail", "&".repeat(16_384));
    let source = format!("<div>{content}</div>");
    let document = parse_markdown(&source);
    let original = document.clone();
    assert_eq!(safe_html::lower(&document).as_ref(), &paragraph(&content));
    assert_eq!(document, original);
    let html = render_html(&source, &HtmlOptions::default()).unwrap();
    assert!(html.contains(&format!("<div>café {} tail</div>", "&amp;".repeat(16_384))));
}

#[test]
fn long_blank_prefixes_trim_once_without_losing_interior_content() {
    let blanks = "<br> \t".repeat(16_384);
    let source = format!("<div>{blanks}  café<br><br>middle  {blanks}</div>");
    let document = parse_markdown(&source);
    let original = document.clone();
    assert_eq!(
        safe_html::lower(&document).blocks,
        vec![Block::Paragraph(vec![
            Inline::Text("café".to_owned()),
            Inline::HardBreak,
            Inline::HardBreak,
            Inline::Text("middle".to_owned()),
        ])]
    );
    assert_eq!(document, original);
    assert!(
        safe_html::lower(&parse_markdown(&format!("<div>{blanks}</div>")))
            .blocks
            .is_empty()
    );
}

#[test]
fn malformed_entities_do_not_swallow_later_valid_entities_or_unicode() {
    let source = concat!(
        "<p>café &CounterClockwiseContourIntegral; &NotNestedGreaterGreater; ",
        "&amp;lt; &unknown; &#00000065; &#000000065; &#0; &#xD800; ",
        "&; &amp &amp; &é;&amp;</p>"
    );
    let expected = concat!(
        "café ∳ ⪢̸ &lt; &unknown; A &#000000065; � � ",
        "&; &amp & &é;&"
    );
    assert_eq!(
        safe_html::lower(&parse_markdown(source)).as_ref(),
        &paragraph(expected)
    );
    for padding in [30, 31, 32, 33] {
        let literal = format!("&{}é;", "x".repeat(padding));
        let raw = format!("<div>{literal}&amp;</div>");
        assert_eq!(
            safe_html::lower(&parse_markdown(&raw)).as_ref(),
            &paragraph(&format!("{literal}&"))
        );
    }
}

#[test]
fn attribute_entities_preserve_source_ranges_and_decode_exactly_once() {
    let destination = format!("docs/café?{}&amp;tail=1", "&".repeat(4096));
    let source = format!("<p><a href='{destination}' title='&amp;lt;'>Read</a></p>");
    let spans: Vec<_> =
        franken_markdown::parse::document_link_targets_with_profile(&source, None).collect();
    assert_eq!(spans.len(), 1);
    assert_eq!(&source[spans[0].0.clone()], destination);
    let decoded = format!("docs/café?{}&tail=1", "&".repeat(4096));
    assert_eq!(spans[0].1, decoded);
    assert_eq!(
        safe_html::lower(&parse_markdown(&source)).blocks,
        vec![Block::Paragraph(vec![Inline::Link {
            dest: decoded,
            title: Some("&lt;".to_owned()),
            content: vec![Inline::Text("Read".to_owned())],
        }])]
    );
}

#[test]
fn decoded_content_reaches_pdf_and_svg_without_reinterpretation() {
    let source = parse_markdown("<div>café &amp; &lt; &#65; &#x3b2; &unknown; &amp;lt;</div>");
    let expected = paragraph("café & < A β &unknown; &lt;");
    assert_eq!(safe_html::lower(&source).as_ref(), &expected);
    assert_eq!(
        render_pdf_document(&source, &PdfOptions::default()).unwrap(),
        render_pdf_document(&expected, &PdfOptions::default()).unwrap()
    );
    assert_eq!(
        render_svg_with_diagnostics(&source, &SvgOptions::default()),
        render_svg_with_diagnostics(&expected, &SvgOptions::default())
    );
}
