//! Multi-chapter EPUB export using the existing parsed book model.

use std::collections::BTreeMap;

use franken_markdown::{Book, HtmlOptions, PdfImageAsset, RenderError, Result};

use super::{
    Block, CONTAINER_XML, DCTERMS_MODIFIED, MIMETYPE, NavHeading, ZipWriter, chapter_xhtml,
    embedded_fonts, escape_xml_attr, escape_xml_text, extract_main_body, fnv1a64,
    heading_links::HeadingLinks, html_fragment_to_xhtml, push_nav_headings, reader_headings,
    resources, theme, validate_xml_characters,
};

#[path = "book_images.rs"]
mod shared_images;

const MAX_CHAPTERS: usize = 4096;
const MAX_RESOURCES: usize = 4096;
const MAX_IMAGE_BYTES: usize = 128 * 1024 * 1024;
const MAX_BOOK_BYTES: usize = 256 * 1024 * 1024;

struct Chapter {
    title: String,
    file: String,
    xhtml: String,
    headings: Vec<NavHeading>,
    content: resources::Chapter,
}

struct PreparedBook {
    chapters: Vec<Chapter>,
    opf: String,
    nav: String,
    fonts: embedded_fonts::Package,
    css: String,
}

/// Render a parsed [`Book`] as one EPUB with a separate XHTML spine item per
/// chapter. Chapter order is the input order; output names are generated,
/// rather than derived from source paths, so flattened-name collisions cannot
/// overwrite chapters or assets.
///
/// Relative links to other chapters (including `../`, percent-encoded UTF-8,
/// queries and fragments) are rewritten to their EPUB destinations. Unique
/// extensionless and directory links, and exact generated HTML page names,
/// address the corresponding spine items. External links and links to files
/// outside the book remain unchanged. Images may be
/// supplied in `opts.image_assets` under book-relative paths; a matching
/// book-relative asset takes precedence over the original destination key.
/// Equal image bytes with the same media type share one publication resource,
/// even when they came from different chapter-relative asset keys. The first
/// occurrence retains its generated filename. Unique payloads, not references,
/// count toward the book's image limits.
/// No filesystem or network access occurs in the render core.
/// Unavailable images retain visible alternative text and original source
/// metadata rather than references to resources absent from the container.
///
/// Publication title, author, language and reader outline depth use explicit
/// options, then first-chapter frontmatter. Each spine item keeps its own title
/// and language override. The reader outline always links to every chapter,
/// even if all its headings exceed the selected depth. `opts.custom_css` replaces the default
/// EPUB stylesheet; otherwise chapters and navigation share `opts.theme`'s
/// typography, spacing and appearance. Supported HTML tables keep canonical
/// safe XHTML cells, spans, groups and rich content; other HTML uses the native
/// lowering. Raw pass-through is never enabled.
/// Each chapter owns its note references and endnotes, including their EPUB
/// semantics, DPUB-ARIA roles, and collision-free citation/return identifiers.
///
/// # Errors
/// Rejects empty books, duplicate or invalid source paths, more than 4096
/// chapters or image resources, more than 128 MiB of image payloads, and more
/// than 256 MiB of uncompressed publication content (chapter markup, metadata,
/// stylesheets, unique images and embedded fonts). This applies with or without
/// supplied fonts; transient base64 copies are not publication content. Each
/// intermediate chapter render is separately bounded to 256 MiB.
/// The single-document image limits also apply to each chapter. Supplied
/// fonts opt into publication-wide TrueType or supported name-keyed CFF1
/// OpenType subsets, with the same font and repertoire limits as
/// single-document EPUB export. Fonts are validated and
/// instanced once per book, declared once, and linked from every chapter and
/// the navigation document. Custom CSS stays verbatim and last in the cascade.
/// XML 1.0-forbidden characters in emitted text or metadata are rejected
/// before any archive bytes are returned.
pub fn render_book_epub(book: &Book, opts: &HtmlOptions) -> Result<Vec<u8>> {
    let prepared = prepare_book(book, opts)?;
    let mut zip = ZipWriter::new();
    zip.add_stored("mimetype", MIMETYPE);
    zip.add_deflated("META-INF/container.xml", CONTAINER_XML.as_bytes());
    zip.add_deflated("OEBPS/content.opf", prepared.opf.as_bytes());
    zip.add_deflated("OEBPS/nav.xhtml", prepared.nav.as_bytes());
    zip.add_deflated("OEBPS/style.css", prepared.css.as_bytes());
    prepared.fonts.write(&mut zip);
    for chapter in &prepared.chapters {
        zip.add_deflated(&format!("OEBPS/{}", chapter.file), chapter.xhtml.as_bytes());
        for resource in &chapter.content.resources {
            let path = format!("OEBPS/{}", resource.href);
            if resource.media_type == "image/svg+xml" {
                zip.add_deflated(&path, &resource.bytes);
            } else {
                zip.add_stored(&path, &resource.bytes);
            }
        }
    }
    Ok(zip.finish())
}

fn invalid(message: &str) -> RenderError {
    RenderError::InvalidInput(format!("epub book: {message}"))
}

fn prepare_book(book: &Book, opts: &HtmlOptions) -> Result<PreparedBook> {
    prepare_book_with_budget(book, opts, MAX_BOOK_BYTES)
}

// The public entrypoint always uses MAX_BOOK_BYTES. A private budget argument
// lets regressions exercise the identical pipeline at exact, small boundaries.
fn prepare_book_with_budget(
    book: &Book,
    opts: &HtmlOptions,
    byte_limit: usize,
) -> Result<PreparedBook> {
    if book.chapters.is_empty() || book.chapters.len() > MAX_CHAPTERS {
        return Err(invalid("expected between 1 and 4096 chapters"));
    }
    let mut repertoire = embedded_fonts::Repertoire::new(embedded_fonts::enabled(opts)?);
    let mut known = BTreeMap::new();
    let mut paths = Vec::with_capacity(book.chapters.len());
    for (index, chapter) in book.chapters.iter().enumerate() {
        if chapter.path.starts_with('/') || has_scheme(&chapter.path) {
            return Err(invalid("chapter paths must be book-relative"));
        }
        let path = normalize_path(&chapter.path)
            .ok_or_else(|| invalid("invalid or escaping chapter source path"))?;
        if known.insert(path.clone(), index).is_some() {
            return Err(invalid("duplicate normalized chapter source path"));
        }
        paths.push(path);
    }

    let known = crate::book::ChapterLinkIndex::new(known);

    // Forward links need every target's source-to-export heading map. Retain
    // only changed IDs, lowering one chapter at a time rather than keeping a
    // second AST for the entire book. The publication pass below still owns
    // each chapter's ordinary resource rewriting and bounded render.
    let heading_links = prepare_heading_links(book, MAX_BOOK_BYTES)?;

    let first = book
        .chapters
        .first()
        .and_then(|chapter| chapter.frontmatter.as_ref());
    let title = opts
        .title
        .as_deref()
        .or_else(|| first.and_then(|fm| fm.title.as_deref()))
        .unwrap_or("Book");
    let lang = opts
        .lang
        .as_deref()
        .or_else(|| first.and_then(|fm| fm.lang.as_deref()))
        .unwrap_or("en");
    let author = opts
        .author
        .as_deref()
        .or_else(|| first.and_then(|fm| fm.author.as_deref()));
    let toc_depth = opts.toc_depth.or_else(|| first.and_then(|fm| fm.toc_depth));
    let css = theme::stylesheet(opts);
    repertoire.add(title)?;
    repertoire.add(&css)?;
    let mut byte_count = 0;
    for size in [css.len(), CONTAINER_XML.len(), MIMETYPE.len()] {
        add_bytes(&mut byte_count, size, byte_limit)?;
    }
    let mut identity = Identity::new();
    for text in ["franken_markdown/epub-book/v1", title, lang, css.as_ref()] {
        identity.part(text);
    }
    if let Some(author) = author {
        identity.part("epub-author-v1");
        identity.part(author);
    }
    let mut images = shared_images::SharedImages::default();
    let mut chapters = Vec::with_capacity(book.chapters.len());
    // Host image/font bytes can be large: clone the options once per book,
    // not once per chapter. Only the title and language change in the loop.
    let mut html_opts = opts.clone();
    html_opts.custom_css = Some(String::new());
    html_opts.allow_raw_html = false;
    html_opts.toc_depth = toc_depth;
    let mut filtered_outline = false;
    for (index, source) in book.chapters.iter().enumerate() {
        let mut doc = source.doc.clone();
        rewrite_blocks(
            &mut doc.blocks,
            index,
            &paths[index],
            &known,
            &heading_links,
            &opts.image_assets,
        );
        let chapter_lang = source
            .frontmatter
            .as_ref()
            .and_then(|fm| fm.lang.as_deref())
            .unwrap_or(lang);
        html_opts.title = Some(source.title.clone());
        html_opts.lang = Some(chapter_lang.to_string());
        let profiled = franken_markdown::apply_profile(&doc, opts.profile);
        let (lowered, _) = franken_markdown::safe_html::lower_for_epub(&profiled);
        let (headings, filtered) = reader_headings(&lowered.blocks, toc_depth);
        filtered_outline |= filtered;
        let (page, has_notes) = franken_markdown::html::render_for_epub(&lowered, &html_opts);
        drop(lowered);
        // Bound one transient render as before, but do not charge its base64
        // image copies to the publication. Only the externalized XHTML and
        // unique image payloads are retained in the archive.
        if page.len() > MAX_BOOK_BYTES {
            return Err(invalid(
                "one chapter render exceeds the 256 MiB scratch limit",
            ));
        }
        let body = extract_main_body(&page)
            .ok_or_else(|| invalid("HTML renderer <main> wrapper not found"))?;
        let body = html_fragment_to_xhtml(body);
        for text in [
            paths[index].as_str(),
            source.title.as_str(),
            chapter_lang,
            body.as_str(),
        ] {
            identity.part(text);
        }
        let mut content = resources::prepare_with_prefix(&body, &format!("chapter-{}-", index + 1))
            .map_err(invalid)?;
        repertoire.add(&source.title)?;
        repertoire.add(&content.body)?;
        images.prepare(index, &mut content)?;
        let wrapped = format!("<main class=\"fmd\">\n{}</main>\n", content.body);
        let xhtml = chapter_xhtml(&source.title, chapter_lang, &wrapped, has_notes);
        add_bytes(&mut byte_count, xhtml.len(), byte_limit)?;
        let mut retained = byte_count;
        add_bytes(&mut retained, images.byte_len(), byte_limit)?;
        chapters.push(Chapter {
            title: source.title.clone(),
            file: chapter_file(index),
            xhtml,
            headings,
            content,
        });
    }
    // Keep the first-use resource in its owning chapter. The existing manifest
    // and ZIP writer then declare/write it exactly once, while every chapter
    // may reference it. SVG/MathML flags remain properties of each chapter.
    for (owner, resource) in images.finish() {
        chapters
            .get_mut(owner)
            .ok_or_else(|| invalid("invalid shared image owner"))?
            .content
            .resources
            .push(resource);
    }
    // Collect every chapter before subsetting: later chapters and titles may
    // introduce glyphs not present in the first. Fonts are never duplicated per
    // spine item, even when many chapters reference the same face.
    let fonts = repertoire.finish(opts)?;
    if let Some(fingerprint) = fonts.fingerprint() {
        identity.part("epub-fonts-v1");
        identity.part(&fingerprint);
    }
    for chapter in &mut chapters {
        fonts.link(&mut chapter.xhtml, opts.custom_css.is_some())?;
        validate_xml_characters(&chapter.xhtml, &chapter.file)?;
    }
    let mut nav = navigation(title, lang, &chapters);
    if filtered_outline {
        identity.part("epub-reader-outline-v1");
        identity.part(&nav);
    }
    let mut opf = package(title, lang, author, &identity.finish(), &chapters);
    fonts.manifest(&mut opf)?;
    fonts.link(&mut nav, opts.custom_css.is_some())?;
    validate_xml_characters(&opf, "content.opf")?;
    validate_xml_characters(&nav, "nav.xhtml")?;
    let prepared = PreparedBook {
        chapters,
        opf,
        nav,
        fonts,
        css: css.into_owned(),
    };
    // Universal final admission, including font-free books. Metadata, linked
    // chapter wrappers, font CSS/subsets and unique image payloads all count.
    check_output(&prepared, byte_limit)?;
    Ok(prepared)
}

fn check_output(book: &PreparedBook, byte_limit: usize) -> Result<usize> {
    let mut total = 0;
    for size in [
        book.opf.len(),
        book.nav.len(),
        book.css.len(),
        CONTAINER_XML.len(),
        MIMETYPE.len(),
        book.fonts.byte_len(),
    ]
    .into_iter()
    .chain(book.chapters.iter().map(|chapter| chapter.xhtml.len()))
    .chain(book.chapters.iter().flat_map(|chapter| {
        chapter
            .content
            .resources
            .iter()
            .map(|resource| resource.bytes.len())
    })) {
        add_bytes(&mut total, size, byte_limit)?;
    }
    Ok(total)
}

fn add_bytes(total: &mut usize, count: usize, byte_limit: usize) -> Result<()> {
    let next = total
        .checked_add(count)
        .ok_or_else(|| invalid("book size overflow"))?;
    if next > byte_limit {
        return Err(invalid(&format!(
            "rendered book exceeds the {byte_limit}-byte limit"
        )));
    }
    *total = next;
    Ok(())
}

fn chapter_file(index: usize) -> String {
    format!("chapter-{}.xhtml", index + 1)
}

fn prepare_heading_links(book: &Book, byte_limit: usize) -> Result<Vec<HeadingLinks>> {
    let mut maps = Vec::with_capacity(book.chapters.len());
    let mut bytes = 0usize;
    for chapter in &book.chapters {
        let links = HeadingLinks::for_document(&chapter.doc)?;
        bytes = links
            .byte_len()
            .and_then(|size| bytes.checked_add(size))
            .filter(|&size| size <= byte_limit)
            .ok_or_else(|| {
                invalid(&format!(
                    "heading link maps exceed the {byte_limit}-byte scratch limit"
                ))
            })?;
        maps.push(links);
    }
    Ok(maps)
}

fn has_scheme(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// Normalize logical book paths, never native filesystem paths.
fn normalize_path(path: &str) -> Option<String> {
    if path.contains('\\') || path.chars().any(char::is_control) || path.ends_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn destination(source: &str, dest: &str) -> Option<(String, String)> {
    // Preserve the shared book resolver's ownership decisions. In particular,
    // encoded network URLs and control characters must not become chapter or
    // image aliases merely because an EPUB contains a matching logical path.
    franken_markdown::book::resolve_book_destination(source, dest)
}

fn rewrite_blocks(
    blocks: &mut [Block],
    source_index: usize,
    source: &str,
    known: &crate::book::ChapterLinkIndex,
    heading_links: &[HeadingLinks],
    assets: &[PdfImageAsset],
) {
    franken_markdown::safe_html::visit_destinations(blocks, &mut |dest, kind| {
        if kind == franken_markdown::safe_html::UrlKind::Link && dest.trim().starts_with(['#', '?'])
        {
            heading_links[source_index].rewrite_local(dest);
            return;
        }
        match kind {
            franken_markdown::safe_html::UrlKind::Link => {
                if let Some((index, suffix)) = known.resolve(source, dest) {
                    let suffix = heading_links[index].rewrite(&suffix).unwrap_or(suffix);
                    *dest = format!("{}{suffix}", chapter_file(index));
                }
            }
            franken_markdown::safe_html::UrlKind::Image => {
                let Some((target, suffix)) = destination(source, dest) else {
                    return;
                };
                let key = format!("{target}{suffix}");
                if assets.iter().any(|asset| asset.destination.trim() == key) {
                    *dest = key;
                }
            }
        }
    });
}

/// Length-prefix every component with a fixed-width integer, independent of
/// native/WASM pointer width. Hash original embedded bytes, not asset names.
struct Identity(u64, u64);

impl Identity {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15)
    }

    fn part(&mut self, text: &str) {
        let len = (text.len() as u64).to_le_bytes();
        self.0 = fnv1a64(fnv1a64(self.0, &len), text.as_bytes());
        self.1 = fnv1a64(fnv1a64(self.1, &len), text.as_bytes());
    }

    fn finish(self) -> String {
        format!(
            "urn:uuid:{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            self.0 >> 32,
            (self.0 >> 16) & 0xFFFF,
            self.0 & 0xFFFF,
            self.1 >> 48,
            self.1 & 0xFFFF_FFFF_FFFF
        )
    }
}

fn package(
    title: &str,
    lang: &str,
    author: Option<&str>,
    identifier: &str,
    chapters: &[Chapter],
) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"bookid\">\n<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n<dc:identifier id=\"bookid\">",
    );
    escape_xml_text(identifier, &mut out);
    out.push_str("</dc:identifier>\n<dc:title>");
    escape_xml_text(title, &mut out);
    out.push_str("</dc:title>\n<dc:language>");
    escape_xml_text(lang, &mut out);
    out.push_str("</dc:language>\n");
    super::push_creator(author, &mut out);
    out.push_str("<meta property=\"dcterms:modified\">");
    out.push_str(DCTERMS_MODIFIED);
    out.push_str("</meta>\n</metadata>\n<manifest>\n<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n<item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n");
    for (index, chapter) in chapters.iter().enumerate() {
        out.push_str(&format!(
            "<item id=\"chapter-{}\" href=\"{}\" media-type=\"application/xhtml+xml\"",
            index + 1,
            chapter.file
        ));
        let properties = match (chapter.content.mathml, chapter.content.svg) {
            (true, true) => "mathml svg",
            (true, false) => "mathml",
            (false, true) => "svg",
            (false, false) => "",
        };
        if !properties.is_empty() {
            out.push_str(&format!(" properties=\"{properties}\""));
        }
        out.push_str("/>\n");
        for (image, resource) in chapter.content.resources.iter().enumerate() {
            out.push_str(&format!(
                "<item id=\"chapter-{}-image-{}\" href=\"",
                index + 1,
                image + 1
            ));
            escape_xml_attr(&resource.href, &mut out);
            out.push_str(&format!("\" media-type=\"{}\"/>\n", resource.media_type));
        }
    }
    out.push_str("</manifest>\n<spine>\n");
    for index in 0..chapters.len() {
        out.push_str(&format!("<itemref idref=\"chapter-{}\"/>\n", index + 1));
    }
    out.push_str("</spine>\n</package>\n");
    out
}

fn navigation(title: &str, lang: &str, chapters: &[Chapter]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"",
    );
    escape_xml_attr(lang, &mut out);
    out.push_str("\" xml:lang=\"");
    escape_xml_attr(lang, &mut out);
    out.push_str("\"><head><title>");
    escape_xml_text(title, &mut out);
    out.push_str("</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n</head><body><nav epub:type=\"toc\" id=\"toc\"><h1>");
    escape_xml_text(title, &mut out);
    out.push_str("</h1>\n<ol>\n");
    for chapter in chapters {
        out.push_str("<li><a href=\"");
        escape_xml_attr(&chapter.file, &mut out);
        out.push_str("\">");
        escape_xml_text(&chapter.title, &mut out);
        out.push_str("</a>");
        if !chapter.headings.is_empty() {
            out.push_str("\n<ol>\n");
            push_nav_headings(&chapter.headings, &chapter.file, &mut out);
            out.push_str("</ol>\n");
        }
        out.push_str("</li>\n");
    }
    out.push_str("</ol>\n</nav></body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use franken_markdown::{BookInput, build_book};

    fn sample() -> Result<Book> {
        build_book(&[
            BookInput {
                path: "guide/first.md".into(),
                source: "# First\n\n[Next](../second.md#second) and [Web](https://example.com/second.md).\n\n## Detail\n".into(),
            },
            BookInput {
                path: "second.md".into(),
                source: "---\nlang: fr\n---\n# Second\n\n[Back](guide/first.md#first)\n".into(),
            },
        ])
    }

    #[test]
    fn chapters_keep_order_links_languages_and_navigation() -> Result<()> {
        let book = sample()?;
        let prepared = prepare_book(&book, &HtmlOptions::default())?;
        assert!(
            prepared.chapters[0]
                .xhtml
                .contains("href=\"chapter-2.xhtml#second\"")
        );
        assert!(
            prepared.chapters[1]
                .xhtml
                .contains("href=\"chapter-1.xhtml#first\"")
        );
        assert!(prepared.chapters[1].xhtml.contains("xml:lang=\"fr\""));
        assert!(
            prepared.chapters[0]
                .xhtml
                .contains("https://example.com/second.md")
        );
        assert!(
            prepared
                .opf
                .contains("<itemref idref=\"chapter-1\"/>\n<itemref idref=\"chapter-2\"/>")
        );
        assert!(prepared.nav.contains("chapter-1.xhtml#detail"));
        assert!(prepared.nav.contains("chapter-2.xhtml#second"));
        assert_eq!(
            render_book_epub(&book, &HtmlOptions::default())?,
            render_book_epub(&book, &HtmlOptions::default())?
        );
        Ok(())
    }

    #[test]
    fn resolves_encoded_paths_without_rewriting_external_or_escaping_links() {
        assert_eq!(
            destination("guide/first.md", "../caf%C3%A9%20notes.md?q=1#part"),
            Some(("café notes.md".into(), "?q=1#part".into()))
        );
        assert_eq!(
            destination("guide/first.md", "/intro.md#top"),
            Some(("intro.md".into(), "#top".into()))
        );
        assert_eq!(
            destination("guide/first.md", "../second.md?time=12:00#part:two"),
            Some(("second.md".into(), "?time=12:00#part:two".into()))
        );
        for dest in [
            "#local",
            "?query",
            "https://example.com/x.md",
            "//host/x.md",
            "mailto:a@b",
            "../../outside.md",
            "%ff.md",
            "%zz.md",
            "bad%",
            "",
        ] {
            assert!(
                destination("guide/first.md", dest).is_none(),
                "rewrote {dest}"
            );
        }
    }

    #[test]
    fn rejects_empty_duplicate_and_escaping_chapters() -> Result<()> {
        assert!(render_book_epub(&Book { chapters: vec![] }, &HtmlOptions::default()).is_err());
        let mut book = sample()?;
        book.chapters[1].path = "guide/./first.md".into();
        assert!(render_book_epub(&book, &HtmlOptions::default()).is_err());
        book.chapters[1].path = "../outside.md".into();
        assert!(render_book_epub(&book, &HtmlOptions::default()).is_err());
        Ok(())
    }

    #[test]
    fn book_relative_assets_are_isolated_and_declared() -> Result<()> {
        let mut book = sample()?;
        for chapter in &mut book.chapters {
            chapter.doc = franken_markdown::parse_markdown("# Image\n\n![shape](figure.svg)");
        }
        let opts = HtmlOptions {
            image_assets: vec![
                PdfImageAsset {
                    destination: "guide/figure.svg".into(),
                    bytes: b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect width=\"10\" height=\"10\"/></svg>".to_vec(),
                },
                PdfImageAsset {
                    destination: "figure.svg".into(),
                    bytes: b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><circle cx=\"10\" cy=\"10\" r=\"5\"/></svg>".to_vec(),
                },
            ],
            ..HtmlOptions::default()
        };
        let prepared = prepare_book(&book, &opts)?;
        assert_eq!(prepared.chapters[0].content.resources.len(), 1);
        assert_eq!(prepared.chapters[1].content.resources.len(), 1);
        assert!(
            prepared.chapters[0]
                .xhtml
                .contains("assets/chapter-1-image-1.svg")
        );
        assert!(
            prepared.chapters[1]
                .xhtml
                .contains("assets/chapter-2-image-1.svg")
        );
        assert_ne!(
            prepared.chapters[0].content.resources[0].bytes,
            prepared.chapters[1].content.resources[0].bytes
        );
        assert_eq!(prepared.opf.matches("properties=\"svg\"").count(), 2);
        Ok(())
    }

    #[test]
    fn styles_and_chapter_order_affect_identity() -> Result<()> {
        let book = sample()?;
        let plain = prepare_book(&book, &HtmlOptions::default())?;
        let opts = HtmlOptions {
            custom_css: Some(".fmd { color: navy; }".into()),
            ..HtmlOptions::default()
        };
        let styled = prepare_book(&book, &opts)?;
        assert_ne!(plain.opf, styled.opf);
        assert!(styled.chapters[0].xhtml.contains("<main class=\"fmd\">"));
        let mut reversed = book;
        reversed.chapters.reverse();
        assert_ne!(
            plain.opf,
            prepare_book(&reversed, &HtmlOptions::default())?.opf
        );
        Ok(())
    }

    #[test]
    fn identity_components_are_unambiguous() {
        let mut first = Identity::new();
        first.part("ab");
        first.part("c");
        let mut second = Identity::new();
        second.part("a");
        second.part("bc");
        assert_ne!(first.finish(), second.finish());
    }
}

#[cfg(test)]
#[path = "book_font_tests.rs"]
mod font_tests;

#[cfg(test)]
#[path = "book_budget_tests.rs"]
mod budget_tests;
