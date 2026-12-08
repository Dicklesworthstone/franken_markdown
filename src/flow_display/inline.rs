//! Inline formatting retained from the shared AST, in reading-text coordinates.
//! No Markdown reparsing and no source-position guessing occurs here.

use super::limits::Projection;
use super::{
    AssetRequestId, BlockMeta, DisplayBlock, FlowDisplayError, PreparedBlock, ResumableFlowDisplay,
    UnresolvedAsset, emit_text,
};
use crate::ast::Inline;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

/// Inline font/decorations, composable with the enclosing block's font role.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowInlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strikethrough: bool,
}

/// Typesetting style of an atomic formula in a block's reading text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowMathStyle {
    Text,
    Display,
}

/// One styled reading-text range. Ranges are ordered, non-overlapping UTF-8
/// boundaries into the corresponding block text (or table cell), NOT Markdown
/// source offsets. Adjacent equal text styles/targets are coalesced; equations
/// retain distinct atomic ranges even when their styles agree. Link targets are
/// retained even when activation is blocked, so hosts can expose diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowInlineRun {
    pub range: Range<usize>,
    pub style: FlowInlineStyle,
    pub link: Option<Arc<str>>,
    /// The range contains exact TeX source, not ordinary prose. Delimiters are
    /// already owned by the enclosing AST span and are not fabricated here.
    pub math: Option<FlowMathStyle>,
}

/// Private image ownership in the unchanged reading-text coordinate space.
/// Empty alt text has an empty range; adjacent decorative images remain distinct.
#[derive(Clone, Debug)]
pub(super) struct FlowInlineImage {
    pub range: Range<usize>,
    pub request_id: AssetRequestId,
    pub style: FlowInlineStyle,
    pub link: Option<Arc<str>>,
}

type CollectedInlines = (String, Vec<FlowInlineRun>, Vec<FlowInlineImage>, usize);

/// Preserve formula identity even through the three-argument shaping API while
/// retaining its established omission of inline face and link styling. Literal
/// code ownership is also retained when prose break hints need interpretation.
pub(super) fn render_runs(
    runs: &[FlowInlineRun],
    styled: bool,
    literal_hints: bool,
) -> Cow<'_, [FlowInlineRun]> {
    if styled {
        return Cow::Borrowed(runs);
    }
    if !runs
        .iter()
        .any(|run| run.math.is_some() || (literal_hints && run.style.code))
    {
        return Cow::Borrowed(&[]);
    }
    let mut plain: Vec<FlowInlineRun> = Vec::new();
    for run in runs {
        if run.math.is_none()
            && let Some(previous) = plain.last_mut().filter(|previous| {
                previous.math.is_none() && previous.style.code == (literal_hints && run.style.code)
            })
        {
            previous.range.end = run.range.end;
        } else {
            plain.push(FlowInlineRun {
                range: run.range.clone(),
                style: FlowInlineStyle {
                    code: literal_hints && run.style.code,
                    ..FlowInlineStyle::default()
                },
                link: None,
                math: run.math,
            });
        }
    }
    Cow::Owned(plain)
}

impl FlowInlineRun {
    /// Conservative activation policy; authorization/navigation belongs to the
    /// host. Reading text never acquires an executable or arbitrary URI scheme.
    #[must_use]
    pub fn active_link_target(&self) -> Option<&str> {
        active_link_target(self.link.as_deref()?)
    }
}

/// Allow fragment/relative references and HTTP(S)/mailto/tel only. Controls are
/// rejected before trimming, including controls at either edge of a target.
///
/// The AST already decodes Markdown escapes/entities, but callers may also
/// construct targets directly or pass them to hosts that decode again. Inspect
/// a bounded, decoded probe to prevent such decoding from enabling a blocked
/// scheme. Never return the probe: accepted destinations retain their original
/// encoding, and rejected destinations remain available in inline metadata.
/// This function never fetches or opens anything.
#[must_use]
pub fn active_link_target(target: &str) -> Option<&str> {
    if target.chars().any(char::is_control) {
        return None;
    }
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let mut probe = Cow::Borrowed(target);
    // Fail closed on excessive nesting instead of permitting an unexamined
    // destination or spending unbounded time unwrapping attacker-controlled text.
    for _ in 0..8 {
        let Cow::Owned(decoded) = decode_activation_probe(&probe) else {
            return allowed_activation_probe(&probe).then_some(target);
        };
        probe = Cow::Owned(decoded);
    }
    None
}

fn allowed_activation_probe(target: &str) -> bool {
    if target.chars().any(char::is_control) || target.contains('\\') {
        return false;
    }
    let target = target.trim();
    if target.is_empty() {
        return false;
    }
    let prefix_end = target.find(['/', '?', '#']).unwrap_or(target.len());
    if let Some(colon) = target[..prefix_end].find(':') {
        let scheme = &target[..colon];
        return ["https", "http", "mailto", "tel"]
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed));
    }
    true
}

/// Decode only ASCII percent escapes and relevant HTML references for policy
/// inspection. Non-ASCII percent-encoded UTF-8 is preserved, not interpreted as
/// individual Latin-1 characters. Ordinary links take the allocation-free path.
fn decode_activation_probe(target: &str) -> Cow<'_, str> {
    if !target.contains(['%', '&']) {
        return Cow::Borrowed(target);
    }
    let mut output = String::new();
    let mut copied = 0;
    let mut offset = 0;
    while offset < target.len() {
        let tail = &target[offset..];
        let decoded = if tail.starts_with('%') {
            tail.as_bytes().get(1..3).and_then(|digits| {
                let high = char::from(digits[0]).to_digit(16)?;
                let low = char::from(digits[1]).to_digit(16)?;
                let value = high * 16 + low;
                (value <= 0x7f).then(|| (char::from_u32(value).unwrap_or('\u{fffd}'), 3))
            })
        } else if tail.starts_with('&') {
            decode_activation_reference(tail)
        } else {
            None
        };
        if let Some((ch, consumed)) = decoded {
            output.push_str(&target[copied..offset]);
            output.push(ch);
            offset += consumed;
            copied = offset;
        } else if let Some(ch) = tail.chars().next() {
            offset += ch.len_utf8();
        } else {
            break;
        }
    }
    if copied == 0 {
        Cow::Borrowed(target)
    } else {
        output.push_str(&target[copied..]);
        Cow::Owned(output)
    }
}

fn decode_activation_reference(tail: &str) -> Option<(char, usize)> {
    for (reference, ch) in [
        ("&colon;", ':'),
        ("&Tab;", '\t'),
        ("&NewLine;", '\n'),
        ("&amp;", '&'),
        ("&AMP;", '&'),
    ] {
        if tail.starts_with(reference) {
            return Some((ch, reference.len()));
        }
    }
    let digits = tail.strip_prefix("&#")?;
    let (digits, radix, prefix) = match digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        Some(digits) => (digits, 16, 3),
        None => (digits, 10, 2),
    };
    let count = digits
        .bytes()
        .take_while(|byte| match radix {
            16 => byte.is_ascii_hexdigit(),
            _ => byte.is_ascii_digit(),
        })
        .count();
    if count == 0 {
        return None;
    }
    let value = u32::from_str_radix(&digits[..count], radix).ok()?;
    let ch = char::from_u32(value)?;
    let consumed = prefix + count + usize::from(digits.as_bytes().get(count) == Some(&b';'));
    Some((ch, consumed))
}

impl ResumableFlowDisplay {
    /// Borrow formatting for an emitted text block. Code blocks have an empty
    /// slice: their block role supplies monospace styling. None means no block.
    #[must_use]
    pub fn inline_runs_for_block(&self, index: usize) -> Option<&[FlowInlineRun]> {
        self.metadata
            .get(index)
            .map(|meta| meta.inline_runs.as_slice())
    }

    /// Borrow formatting in one emitted table cell's reading-text coordinates.
    #[must_use]
    pub fn inline_runs_for_cell(&self, block: usize, column: usize) -> Option<&[FlowInlineRun]> {
        self.metadata
            .get(block)?
            .cell_runs
            .get(column)
            .map(Vec::as_slice)
    }

    /// Retained link destination enclosing a standalone image block, including
    /// blocked targets. Mixed inline images expose their active display anchors.
    #[must_use]
    pub fn image_link_for_block(&self, index: usize) -> Option<&str> {
        self.metadata.get(index)?.image_link.as_deref()
    }
}

struct Context<'a> {
    inline: &'a Inline,
    style: FlowInlineStyle,
    link: Option<Arc<str>>,
}

enum Leaf<'a> {
    Text(Cow<'a, str>),
    Html(&'a str),
    Math {
        source: &'a str,
        style: FlowMathStyle,
    },
    Image {
        alt: &'a str,
        dest: &'a str,
    },
}

struct Walker<'a> {
    stack: Vec<Context<'a>>,
}

impl<'a> Walker<'a> {
    fn new(inlines: &'a [Inline]) -> Self {
        Self {
            stack: inlines
                .iter()
                .rev()
                .map(|inline| Context {
                    inline,
                    style: FlowInlineStyle::default(),
                    link: None,
                })
                .collect(),
        }
    }
}

impl<'a> Iterator for Walker<'a> {
    type Item = (Leaf<'a>, FlowInlineStyle, Option<Arc<str>>);

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(Context {
            inline,
            mut style,
            mut link,
        }) = self.stack.pop()
        {
            let children = match inline {
                Inline::Emphasis(children) => {
                    style.italic = true;
                    Some(children)
                }
                Inline::Strong(children) => {
                    style.bold = true;
                    Some(children)
                }
                Inline::Strikethrough(children) => {
                    style.strikethrough = true;
                    Some(children)
                }
                Inline::Link { content, dest, .. } => {
                    link = Some(Arc::from(dest.as_str()));
                    Some(content)
                }
                _ => None,
            };
            if let Some(children) = children {
                self.stack
                    .extend(children.iter().rev().map(|inline| Context {
                        inline,
                        style,
                        link: link.clone(),
                    }));
                continue;
            }
            let leaf = match inline {
                Inline::Text(text) => Leaf::Text(Cow::Borrowed(text)),
                Inline::Html(text) => Leaf::Html(text),
                Inline::Math(source) => Leaf::Math {
                    source,
                    style: FlowMathStyle::Text,
                },
                Inline::DisplayMath(source) => Leaf::Math {
                    source,
                    style: FlowMathStyle::Display,
                },
                Inline::Code(text) => {
                    style.code = true;
                    Leaf::Text(Cow::Borrowed(text))
                }
                Inline::SoftBreak => Leaf::Text(Cow::Borrowed(" ")),
                Inline::HardBreak => Leaf::Text(Cow::Borrowed("\n")),
                Inline::FootnoteRef { id } => Leaf::Text(Cow::Owned(format!("[^{id}]"))),
                Inline::Image { alt, dest, .. } => Leaf::Image { alt, dest },
                // Container variants were consumed above.
                Inline::Emphasis(_)
                | Inline::Strong(_)
                | Inline::Strikethrough(_)
                | Inline::Link { .. } => continue,
            };
            return Some((leaf, style, link));
        }
        None
    }
}

#[derive(Default)]
struct Builder {
    text: String,
    runs: Vec<FlowInlineRun>,
    bytes: usize,
}

impl Builder {
    fn append(
        &mut self,
        text: &str,
        style: FlowInlineStyle,
        link: Option<Arc<str>>,
        math: Option<FlowMathStyle>,
        limit: usize,
    ) -> Result<(), FlowDisplayError> {
        if text.is_empty() {
            return Ok(());
        }
        let merge = math.is_none()
            && self
                .runs
                .last()
                .is_some_and(|run| run.math.is_none() && run.style == style && run.link == link);
        // Conservative: count a target per retained run even when Arc shares
        // its allocation. This also bounds repeated target comparisons/hashing.
        let link_bytes = if merge {
            0
        } else {
            link.as_ref().map_or(0, |s| s.len())
        };
        let next = self
            .bytes
            .checked_add(text.len())
            .and_then(|n| n.checked_add(link_bytes))
            .filter(|n| *n <= limit)
            .ok_or_else(|| FlowDisplayError::BudgetExceeded("inline output bytes".to_owned()))?;
        let start = self.text.len();
        self.text.push_str(text);
        if merge {
            if let Some(last) = self.runs.last_mut() {
                last.range.end = self.text.len();
            }
        } else {
            self.runs.push(FlowInlineRun {
                range: start..self.text.len(),
                style,
                link,
                math,
            });
        }
        self.bytes = next;
        Ok(())
    }

    fn emit(
        &mut self,
        meta: &mut BlockMeta,
        output: &mut Projection<'_>,
    ) -> Result<(), FlowDisplayError> {
        meta.inline_runs = std::mem::take(&mut self.runs);
        self.bytes = 0;
        emit_text(std::mem::take(&mut self.text), meta, output)
    }
}

/// Preserve real raw-HTML image references without interpreting literal code
/// or reparsing Markdown. The shared HTML tokenizer skips comments and quoted
/// attribute contents. A raw img remains an asset even inside pre/code: HTML
/// publication can retain that actual element when allow_html is enabled.
fn images_in_inline_html(inlines: &[Inline]) -> impl Iterator<Item = (String, String)> + '_ {
    Walker::new(inlines)
        .filter_map(|(leaf, _, _)| match leaf {
            Leaf::Html(raw) => Some(crate::safe_html::image_references(raw)),
            _ => None,
        })
        .flatten()
}

/// Register one inline or publication-only occurrence under the same count/byte limits
/// as painted images. Admission precedes copying destination and alt strings.
pub(super) fn record_publication_asset(
    meta: &mut BlockMeta,
    output: &Projection<'_>,
    next_id: &mut u64,
    destination: &str,
    alt: &str,
    remaining: &mut usize,
) -> Result<(), FlowDisplayError> {
    if meta.publication_assets.len() >= output.remaining_assets() {
        return Err(FlowDisplayError::BudgetExceeded(
            "asset requests".to_owned(),
        ));
    }
    let bytes = destination
        .len()
        .checked_add(alt.len())
        .and_then(|bytes| remaining.checked_sub(bytes))
        .ok_or_else(|| FlowDisplayError::BudgetExceeded("asset output bytes".to_owned()))?;
    meta.publication_assets.push(UnresolvedAsset {
        id: AssetRequestId(*next_id),
        kind: "image",
        reference: destination.to_owned(),
        source_offset: meta.span.start,
        generation: 0,
        estimated_width: 320,
        estimated_height: 240,
        alt_text: alt.to_owned(),
    });
    *next_id += 1;
    *remaining = bytes;
    Ok(())
}

/// Retain image occurrences beside their unchanged alt-text reading ranges.
/// The returned remaining byte budget includes text, links and asset metadata,
/// allowing subsequent cells in the same row to share one admission budget.
pub(super) fn collect(
    inlines: &[Inline],
    meta: &mut BlockMeta,
    output: &Projection<'_>,
    next_id: &mut u64,
    limit: usize,
) -> Result<CollectedInlines, FlowDisplayError> {
    let mut builder = Builder::default();
    let mut images = Vec::new();
    let mut remaining = limit;
    for (leaf, style, link) in Walker::new(inlines) {
        match leaf {
            Leaf::Text(text) => builder.append(&text, style, link, None, remaining)?,
            Leaf::Html(raw) => builder.append(raw, style, link, None, remaining)?,
            Leaf::Math {
                source,
                style: math,
            } => builder.append(source, style, link, Some(math), remaining)?,
            Leaf::Image { alt, dest } => {
                let request_id = AssetRequestId(*next_id);
                record_publication_asset(meta, output, next_id, dest, alt, &mut remaining)?;
                remaining = remaining
                    .checked_sub(link.as_ref().map_or(0, |target| target.len()))
                    .ok_or_else(|| {
                        FlowDisplayError::BudgetExceeded("inline image link bytes".to_owned())
                    })?;
                let start = builder.text.len();
                builder.append(alt, style, link.clone(), None, remaining)?;
                images.push(FlowInlineImage {
                    range: start..builder.text.len(),
                    request_id,
                    style,
                    link,
                });
            }
        }
    }
    remaining = remaining
        .checked_sub(builder.bytes)
        .ok_or_else(|| FlowDisplayError::BudgetExceeded("inline output bytes".to_owned()))?;
    for (destination, alt) in images_in_inline_html(inlines) {
        record_publication_asset(meta, output, next_id, &destination, &alt, &mut remaining)?;
    }
    Ok((builder.text, builder.runs, images, remaining))
}

pub(super) fn emit_inlines(
    inlines: &[Inline],
    meta: &mut BlockMeta,
    output: &mut Projection<'_>,
    next_id: &mut u64,
) -> Result<(), FlowDisplayError> {
    // Preserve standalone figures for image-only paragraphs. A real mixture
    // of prose/formulas and images belongs to one measured inline flow.
    let mut has_image = false;
    let mut has_content = false;
    for (leaf, _, _) in Walker::new(inlines) {
        match leaf {
            Leaf::Image { .. } => has_image = true,
            Leaf::Text(text) => has_content |= !text.trim().is_empty(),
            Leaf::Html(raw) => has_content |= !raw.trim().is_empty(),
            Leaf::Math { .. } => has_content = true,
        }
    }
    // An authored empty description separates adjacent groups of terms. Keep
    // its reading node without making an extra visual line or a phantom figure.
    if !has_content && !has_image && meta.definition_part.is_some() {
        return output.push_back(PreparedBlock {
            block: DisplayBlock::Paragraph {
                text: String::new(),
            },
            meta: meta.clone(),
        });
    }
    if has_image && has_content {
        let (text, runs, images, _) =
            collect(inlines, meta, output, next_id, output.remaining_bytes())?;
        meta.inline_runs = runs;
        meta.inline_images = images;
        return emit_text(text, meta, output);
    }
    let mut remaining = output.remaining_bytes();
    for (destination, alt) in images_in_inline_html(inlines) {
        record_publication_asset(meta, output, next_id, &destination, &alt, &mut remaining)?;
    }
    let mut publication_bytes = output.remaining_bytes() - remaining;
    let mut builder = Builder::default();
    for (leaf, style, link) in Walker::new(inlines) {
        let text_limit = output.remaining_bytes().saturating_sub(publication_bytes);
        match leaf {
            Leaf::Text(text) => builder.append(&text, style, link, None, text_limit)?,
            Leaf::Html(raw) => builder.append(raw, style, link, None, text_limit)?,
            Leaf::Math {
                source,
                style: math,
            } => builder.append(source, style, link, Some(math), text_limit)?,
            Leaf::Image { alt, dest } => {
                builder.emit(meta, output)?;
                let asset = UnresolvedAsset {
                    id: AssetRequestId(*next_id),
                    kind: "image",
                    reference: dest.to_owned(),
                    source_offset: meta.span.start,
                    generation: 0,
                    estimated_width: 320,
                    estimated_height: 240,
                    alt_text: alt.to_owned(),
                };
                *next_id += 1;
                let mut image_meta = meta.clone();
                image_meta.image_link = link;
                output.push_back(PreparedBlock {
                    block: DisplayBlock::UnresolvedAsset(asset),
                    meta: image_meta,
                })?;
                // Raw HTML occurrences belong to exactly one emitted block,
                // even when a paragraph is split around several painted images.
                meta.publication_assets.clear();
                publication_bytes = 0;
            }
        }
    }
    builder.emit(meta, output)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::flow_display::FlowDisplayLimits;

    #[test]
    fn formulas_keep_atomic_identity_inside_reading_text_and_plain_adapters() {
        let input = [
            Inline::Text("before ".to_owned()),
            Inline::Strong(vec![Inline::Link {
                content: vec![Inline::Math("a".to_owned()), Inline::Math("b".to_owned())],
                dest: "#result".to_owned(),
                title: None,
            }]),
            Inline::DisplayMath("\\frac{1}{\n2}".to_owned()),
            Inline::Code("$literal$".to_owned()),
        ];
        let limits = FlowDisplayLimits::default();
        let output = Projection::new(&limits);
        let mut meta = BlockMeta::default();
        let mut next_id = 1;
        let (text, runs, _, _) = collect(&input, &mut meta, &output, &mut next_id, 4096).unwrap();
        assert_eq!(text, "before ab\\frac{1}{\n2}$literal$");
        let formulas: Vec<_> = runs.iter().filter(|run| run.math.is_some()).collect();
        assert_eq!(formulas.len(), 3);
        assert_eq!(&text[formulas[0].range.clone()], "a");
        assert_eq!(&text[formulas[1].range.clone()], "b");
        assert_eq!(formulas[0].math, Some(FlowMathStyle::Text));
        assert!(formulas[0].style.bold);
        assert_eq!(formulas[0].active_link_target(), Some("#result"));
        assert_eq!(formulas[2].math, Some(FlowMathStyle::Display));
        let plain = render_runs(&runs, false, false);
        assert_eq!(plain.iter().filter(|run| run.math.is_some()).count(), 3);
        assert!(
            plain
                .iter()
                .all(|run| run.style == FlowInlineStyle::default() && run.link.is_none())
        );
        assert!(runs.last().unwrap().style.code);
        assert_eq!(runs.last().unwrap().math, None);
    }

    #[test]
    fn nesting_links_unicode_and_code_retain_exact_reading_ranges() {
        let source = "A **bold *é* end** [link `code`][r] ~~gone~~.\n\n[r]: https://example.com\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        engine.process_all().unwrap();
        let DisplayBlock::Paragraph { text } = &engine.blocks()[0] else {
            panic!("paragraph");
        };
        assert_eq!(text, "A bold é end link code gone.");
        let runs = engine.inline_runs_for_block(0).unwrap();
        let mut end = 0;
        for run in runs {
            assert_eq!(run.range.start, end);
            assert!(text.get(run.range.clone()).is_some());
            end = run.range.end;
        }
        assert_eq!(end, text.len());
        assert!(
            runs.iter()
                .any(|r| &text[r.range.clone()] == "é" && r.style.bold && r.style.italic)
        );
        assert!(runs.iter().any(|r| &text[r.range.clone()] == "code"
            && r.style.code
            && r.active_link_target() == Some("https://example.com")));
        assert!(
            runs.iter()
                .any(|r| &text[r.range.clone()] == "gone" && r.style.strikethrough)
        );
    }

    #[test]
    fn style_is_retained_in_headings_tables_and_through_inline_images() {
        let source =
            "# **Title**\n\n| *Head* |\n| --- |\n| `cell` |\n\n**before ![alt](x.png) after**\n";
        let mut engine = ResumableFlowDisplay::new(source, 1);
        engine.process_all().unwrap();
        assert!(engine.inline_runs_for_block(0).unwrap()[0].style.bold);
        assert!(engine.inline_runs_for_cell(1, 0).unwrap()[0].style.italic);
        assert!(engine.inline_runs_for_cell(2, 0).unwrap()[0].style.code);
        for (index, block) in engine.blocks().iter().enumerate().skip(3) {
            if let DisplayBlock::Paragraph { text } = block {
                let runs = engine.inline_runs_for_block(index).unwrap();
                assert_eq!(runs[0].range, 0..text.len());
                assert!(runs[0].style.bold);
            }
        }
        assert_eq!(engine.unresolved_assets().len(), 1);
    }

    #[test]
    fn image_links_and_blocked_destinations_are_retained_without_activation() {
        let mut engine = ResumableFlowDisplay::new(
            "[![a](a.png)](https://example.com) [bad](javascript:alert)",
            8,
        );
        engine.process_all().unwrap();
        assert_eq!(engine.blocks().len(), 1);
        assert_eq!(
            engine.metadata[0].inline_images[0].link.as_deref(),
            Some("https://example.com")
        );
        let runs = engine.inline_runs_for_block(0).unwrap();
        let bad = runs
            .iter()
            .find(|run| run.link.as_deref() == Some("javascript:alert"))
            .unwrap();
        assert_eq!(bad.link.as_deref(), Some("javascript:alert"));
        assert_eq!(bad.active_link_target(), None);
        for target in [
            "javascript:x",
            "data:text/html,x",
            "file:///etc/passwd",
            "https:\\evil",
            "java\tscript:x",
            "",
            "vbscript:x",
        ] {
            assert!(active_link_target(target).is_none(), "{target:?}");
        }
        for target in [
            "#section",
            "../guide.md#part",
            "https://example.com",
            "HTTP://example.com",
            "mailto:a@example.com",
            "/path/a:b",
        ] {
            assert_eq!(active_link_target(target), Some(target));
        }
    }

    #[test]
    fn activation_rejects_edge_controls_and_encoded_scheme_bypasses() {
        for target in [
            "\thttps://example.com",
            "https://example.com\n",
            "\u{0085}#section",
            "%6a%61vascript%3Aalert(1)",
            "java%09script:alert(1)",
            "javascript&colon;alert(1)",
            "javascript&#58;alert(1)",
            "javascript&#x3a;alert(1)",
            "javascript&#58alert(1)",
            "&#106;avascript:alert(1)",
            "java&Tab;script:alert(1)",
            "java&NewLine;script:alert(1)",
            "%256aavascript%253aalert(1)",
            "javascript&amp;colon;alert(1)",
            "data%3atext/html,payload",
            "https:%5c%5cevil.example",
            "https://example.com/%0d%0aheader",
        ] {
            assert_eq!(active_link_target(target), None, "{target:?}");
        }
    }

    #[test]
    fn activation_preserves_safe_encoding_and_relative_url_semantics() {
        for target in [
            "https://example.com/a%20b?q=a%26b#part",
            "mailto:a@example.com",
            "tel:+1-555-0100",
            "TEL:+1-555-0100",
            "../résumé%20final.md",
            "/path/a:b",
            "./a:b",
            "?next=javascript:literal",
            "#javascript:literal",
            "https://example.com/%F0%9F%98%80",
            "//example.com/path",
            "https://example.com/?x=1&amp;y=2",
            "#日本語",
        ] {
            assert_eq!(active_link_target(target), Some(target), "{target:?}");
        }
        assert_eq!(
            active_link_target("  https://example.com  "),
            Some("https://example.com")
        );
        assert!(matches!(
            decode_activation_probe("https://example.com"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            decode_activation_probe("résumé%F0%9F%98%80"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn activation_decoding_is_bounded_and_never_rewrites_metadata() {
        let mut target = "javascript:alert(1)".to_owned();
        for _ in 0..16 {
            target = target.replace('%', "%25").replace(':', "%3a");
        }
        assert_eq!(active_link_target(&target), None);
        let run = FlowInlineRun {
            math: None,
            range: 0..5,
            style: FlowInlineStyle::default(),
            link: Some(Arc::from(target.as_str())),
        };
        assert_eq!(run.active_link_target(), None);
        assert_eq!(run.link.as_deref(), Some(target.as_str()));
    }

    #[test]
    fn link_retention_is_budgeted_and_failure_is_atomic() {
        let limits = FlowDisplayLimits {
            max_output_bytes: 8,
            ..FlowDisplayLimits::default()
        };
        let mut engine =
            ResumableFlowDisplay::try_with_limits("[x](https://example.com)", 1, 1, limits)
                .unwrap();
        assert!(matches!(
            engine.step(),
            Err(FlowDisplayError::BudgetExceeded(_))
        ));
        assert!(engine.blocks().is_empty());
        assert!(engine.metadata.is_empty());
    }

    #[test]
    fn emission_batch_sizes_do_not_change_inline_metadata() {
        let source =
            "# *Title*\n\n**one ![a](a.png) two** [x](#title)\n\n| Head |\n| --- |\n| ~~cell~~ |";
        let mut whole = ResumableFlowDisplay::new(source, usize::MAX);
        whole.process_all().unwrap();
        for batch in [1, 2, 3, 8] {
            let mut stepped = ResumableFlowDisplay::new(source, batch);
            stepped.process_all().unwrap();
            assert_eq!(stepped.blocks(), whole.blocks());
            for index in 0..whole.blocks().len() {
                assert_eq!(
                    stepped.inline_runs_for_block(index),
                    whole.inline_runs_for_block(index)
                );
                assert_eq!(
                    stepped.inline_runs_for_cell(index, 0),
                    whole.inline_runs_for_cell(index, 0)
                );
                assert_eq!(
                    stepped.image_link_for_block(index),
                    whole.image_link_for_block(index)
                );
            }
        }
    }
}
