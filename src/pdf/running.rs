//! Opt-in running page chrome (GH #13): left/center/right text slots in the
//! header and footer margin bands, a closed token set, optional rules and
//! decorative host-supplied images.
//!
//! Chrome is resolved against the final page geometry before layout-dependent
//! work, expanded per page once the page count is known (so every glyph it
//! draws is part of the document's font subset), and painted after pagination
//! as `/Artifact` pagination content. It never feeds layout, pagination or the
//! structure tree. Default options resolve to `None`, so default output bytes
//! are untouched.

use super::{
    EmbeddedFace, EmbeddedFaceLookup, F_BODY, Faces, Fill, HeadingSource, ImageLine, Line,
    LinkAnnotation, PageBreakPlan, PageGeom, PageNotes, Palette, PdfImageData, Seg, ShapedRunCache,
    SvgPageResources, append_actual_text_start, append_oriented_image_xobject_do,
    append_rgb_stroke_line_operator, append_svg_text_viewport_clip, draw_seg, draw_svg_image,
    fallback_slot_runs, font_size_of, next_placed_page, parse_pdf_image_asset, seg_text_hash,
    text_composition, text_positioning,
};
use crate::ast::{Block, Document};
use crate::text::Direction;
use crate::text::shaping::ShapeBudget;
use crate::text::text_run::bidi::BidiParagraph;
use crate::{PdfOptions, PdfRunningBand, PdfRunningImage, PdfRunningImagePosition, RenderError};
use std::{collections::BTreeMap, fmt, rc::Rc, sync::Arc};

/// Minimum horizontal clearance between neighbouring slots.
const SLOT_GAP_PT: f32 = 12.0;
/// Clearance between a logo and text on the same side of a band.
const IMAGE_TEXT_GAP_PT: f32 = 4.0;
/// Share of the content width a side slot may take when a center slot exists.
const SIDE_SHARE_WITH_CENTER: f32 = 0.4;
/// Clearance between band text and its rule.
const RULE_GAP_PT: f32 = 3.0;
/// Rule stroke width (a hairline that survives print).
const RULE_WIDTH_PT: f32 = 0.5;
/// The band text baseline never sits closer than this to the paper edge
/// (the historical folio position: `max(bottom / 2, 18)`).
const MIN_EDGE_OFFSET_PT: f32 = 18.0;
/// Chrome size relative to the body size: 9 pt at the 11 pt default, the
/// historical folio size.
const SIZE_RATIO: f32 = 9.0 / 11.0;

/// One parsed template piece. Static tokens are substituted at resolve time;
/// only the page-dependent ones survive.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    Page,
    Pages,
    Section,
    Chapter,
}

/// A coherent heading pair. Titles are shared across continuation pages, so
/// a long heading is retained once rather than copied for every physical page.
#[derive(Debug, Clone, Default)]
struct PageContext {
    section: Rc<str>,
    chapter: Rc<str>,
}

#[derive(Debug)]
struct SourceHeading {
    title: Rc<str>,
    level: u8,
    chapter_scope: u32,
    chapter_title: Option<Rc<str>>,
}

/// Only headings in ordinary source flow may change running text. Prepared
/// footnote definitions are excluded, and headings manufactured during layout
/// (such as the trailing Notes label) cannot acquire source authority.
#[derive(Debug, Default)]
struct SourceHeadings {
    indices: BTreeMap<usize, usize>,
    ordered: Vec<SourceHeading>,
    chapters: BTreeMap<u32, Rc<str>>,
}

impl SourceHeadings {
    #[cfg(test)]
    fn from_document(doc: &Document) -> Self {
        Self::from_document_with_chapters(doc, &super::language::EMPTY)
    }

    fn from_document_with_chapters(doc: &Document, context: &super::language::Context) -> Self {
        fn visit(
            blocks: &[Block],
            scope: u32,
            context: &super::language::Context,
            headings: &mut SourceHeadings,
        ) {
            for block in blocks {
                let scope = context.chapter_scope(block).unwrap_or(scope);
                match block {
                    Block::Heading { level, inlines } => {
                        let title = HeadingSource::from_inlines(inlines).title;
                        let title: String = title
                            .chars()
                            .map(|c| if c.is_control() { ' ' } else { c })
                            .collect();
                        headings
                            .indices
                            .insert(std::ptr::from_ref(block) as usize, headings.ordered.len());
                        headings.ordered.push(SourceHeading {
                            title: Rc::from(title),
                            level: (*level).clamp(1, 6),
                            chapter_scope: scope,
                            chapter_title: headings.chapters.get(&scope).map(Rc::clone),
                        });
                    }
                    Block::BlockQuote(inner) => visit(inner, scope, context, headings),
                    Block::List(list) => {
                        for item in &list.items {
                            visit(&item.blocks, scope, context, headings);
                        }
                    }
                    // Do not visit a note's children, even when a note is
                    // eventually moved into ordinary endnote pagination.
                    _ => {}
                }
            }
        }
        let mut headings = Self {
            chapters: context
                .chapters
                .iter()
                .map(|(scope, title)| (scope, Rc::from(title.as_ref())))
                .collect(),
            ..Self::default()
        };
        visit(&doc.blocks, 0, context, &mut headings);
        headings
    }

    fn for_line(&self, line: &Line) -> Option<&SourceHeading> {
        if line.flow.note != 0 || line.flow.note_owner != 0 || line.flow.document_language {
            return None;
        }
        let identity = line.heading_source.as_ref()?.source_identity?;
        self.indices
            .get(&identity)
            .and_then(|&index| self.ordered.get(index))
    }
}

impl PageContext {
    fn enter(&mut self, heading: &SourceHeading) {
        self.section = Rc::clone(&heading.title);
        if let Some(title) = &heading.chapter_title {
            self.chapter = Rc::clone(title);
        } else if heading.level == 1 {
            self.chapter = Rc::clone(&heading.title);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BandKind {
    Header,
    Footer,
}

impl BandKind {
    const fn marker(self) -> &'static str {
        match self {
            Self::Header => "/Artifact <</Type /Pagination /Subtype /Header>> BDC\n",
            Self::Footer => "/Artifact <</Type /Pagination /Subtype /Footer>> BDC\n",
        }
    }
}

/// Static values for the closed token set.
struct TokenValues {
    title: String,
    author: String,
    date: String,
}

#[derive(Debug)]
struct BandSpec {
    kind: BandKind,
    /// Left, center, right. An empty vector is an absent slot.
    slots: [Vec<Piece>; 3],
    /// The band became empty only because unavailable heading tokens vanished.
    /// Other explicit bands retain their historical margin-admission behavior.
    empty_context: bool,
    baseline: f32,
    rule_y: Option<f32>,
    image: Option<ImagePlacement>,
}

/// Decode at most once per band and share the payload across page expansion.
/// Debug output deliberately describes the assets without dumping their bytes.
#[derive(Clone, Default)]
struct Images(Vec<Rc<ImageLine>>);

impl fmt::Debug for Images {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(
                self.0
                    .iter()
                    .map(|image| (&image.image.key, image.width_pt, image.height_pt)),
            )
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ImagePlacement {
    index: usize,
    side: usize,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

/// Running chrome resolved against one render's options and page geometry.
#[derive(Debug)]
pub(super) struct RunningSpec {
    bands: Vec<BandSpec>,
    images: Images,
    skip_first_page: bool,
    size: f32,
    headings: SourceHeadings,
}

/// One drawn slot: its fitted text, split into per-face pieces so glyphs the
/// body face lacks (CJK, math and arrow symbols) use the same fallback faces
/// as body text instead of drawing `.notdef`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ChromeRun {
    x: f32,
    width: f32,
    text: String,
    /// `(slot, text, width)` in drawing order; concatenated texts == `text`.
    pieces: Vec<(u8, String, f32)>,
    /// Directional source clusters stay in logical order, with independently
    /// retained visual positions. An appended ellipsis is a generated piece.
    shaped: Vec<ChromePiece>,
}

#[derive(Debug, Clone, PartialEq)]
struct ChromePiece {
    x: f32,
    slot: u8,
    text: String,
    width: f32,
    positioned: Option<Arc<text_positioning::Run>>,
}

impl From<Seg> for ChromePiece {
    fn from(seg: Seg) -> Self {
        Self {
            x: seg.x,
            slot: seg.slot,
            text: seg.text,
            width: seg.width,
            positioned: seg.positioned,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct BandPaint {
    kind: BandKind,
    baseline: f32,
    rule_y: Option<f32>,
    runs: Vec<ChromeRun>,
    image: Option<ImagePlacement>,
}

/// Every page's expanded, fitted chrome, indexed by physical page.
#[derive(Debug, Default)]
pub(super) struct ChromePages {
    pages: Vec<Vec<BandPaint>>,
    images: Images,
    size: f32,
    left: f32,
    content_w: f32,
    /// Layout is collected before the writer's fallible pre-subset admission.
    /// A failed slot must never become an unshaped or silently omitted title.
    failure: Option<String>,
}

/// Borrowed text and geometry from a final, page-expanded running band.
/// Decorative rules and images are not represented as invented text.
pub(super) struct VerificationRun<'a> {
    pub text: &'a str,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub size: f32,
    pub kind: &'static str,
}

impl ChromePages {
    pub(super) fn verification_runs(
        &self,
        page_index: usize,
    ) -> impl Iterator<Item = VerificationRun<'_>> {
        self.pages
            .get(page_index)
            .into_iter()
            .flatten()
            .flat_map(move |band| {
                band.runs.iter().map(move |run| VerificationRun {
                    text: &run.text,
                    x: run.x,
                    y: band.baseline,
                    width: run.width,
                    size: self.size,
                    kind: match band.kind {
                        BandKind::Header => "running_header",
                        BandKind::Footer => "running_footer",
                    },
                })
            })
    }

    /// The font's global ascent/descent cannot bound an attached stack of
    /// marks. Check the actual fitted, page-expanded text before embedding or
    /// drawing it, and keep an existing rule clear of the positioned ink.
    /// Ordinary bands retain exactly the geometry resolved from font metrics.
    pub(super) fn fit_positioned_ink(
        &mut self,
        faces: &Faces,
        page: PageGeom,
    ) -> crate::Result<()> {
        if let Some(reason) = &self.failure {
            return Err(RenderError::InvalidInput(reason.clone()));
        }
        for svg in self.images().filter_map(|image| image.vector.as_ref()) {
            super::bidi::validate_svg(svg)?;
        }
        let size = font_size_of(self.size);
        for band in self.pages.iter_mut().flatten() {
            let mut positioned = false;
            let mut above = 0.0_f32;
            let mut below = 0.0_f32;
            for (slot, text, _) in band.runs.iter().flat_map(|run| &run.pieces) {
                super::bidi::validate_unretained(text)?;
                if let Some(run) = text_positioning::prepare(faces.face(*slot), text).run {
                    positioned = true;
                    let ink = run.ink(size);
                    above = above.max(ink.0);
                    below = below.max(ink.1);
                }
            }
            for piece in band.runs.iter().flat_map(|run| &run.shaped) {
                let run = piece
                    .positioned
                    .clone()
                    .or_else(|| text_positioning::prepare(faces.face(piece.slot), &piece.text).run);
                if let Some(run) = run {
                    positioned = true;
                    let ink = run.ink(size);
                    above = above.max(ink.0);
                    below = below.max(ink.1);
                }
            }
            if !positioned {
                continue;
            }
            let top = band.baseline + above;
            let bottom = band.baseline - below;
            match band.kind {
                BandKind::Header => {
                    if let Some(rule) = &mut band.rule_y {
                        *rule = rule.min(bottom - RULE_GAP_PT);
                    }
                    let lowest = band
                        .rule_y
                        .map_or(bottom, |rule| bottom.min(rule - RULE_WIDTH_PT / 2.0));
                    let needed = page.height - lowest;
                    if needed > page.top || top > page.height {
                        return Err(does_not_fit("header", "top", page.top, needed));
                    }
                }
                BandKind::Footer => {
                    if let Some(rule) = &mut band.rule_y {
                        *rule = rule.max(top + RULE_GAP_PT);
                    }
                    let highest = band
                        .rule_y
                        .map_or(top, |rule| top.max(rule + RULE_WIDTH_PT / 2.0));
                    if highest > page.bottom || bottom < 0.0 {
                        return Err(does_not_fit("footer", "bottom", page.bottom, highest));
                    }
                }
            }
        }
        Ok(())
    }

    /// Only assets that appear on a painted page participate in resource and
    /// font collection. In particular, a skipped one-page document embeds none.
    pub(super) fn images(&self) -> impl Iterator<Item = &PdfImageData> {
        self.images.0.iter().map(|image| &image.image)
    }

    /// All text this render will draw, with the font slot carrying it, for
    /// font subsetting.
    pub(super) fn texts(&self) -> impl Iterator<Item = (u8, &str)> {
        self.pages.iter().flatten().flat_map(|band| {
            band.runs.iter().flat_map(|run| {
                run.pieces
                    .iter()
                    .map(|(slot, text, _)| (*slot, text.as_str()))
                    .chain(
                        run.shaped
                            .iter()
                            .filter(|piece| piece.positioned.is_none())
                            .map(|piece| (piece.slot, piece.text.as_str())),
                    )
            })
        })
    }

    /// Contextual forms and marks must enter the subset as the exact retained
    /// glyphs that will be painted, rather than reshaping isolated clusters.
    pub(super) fn positioned_texts(
        &self,
    ) -> impl Iterator<Item = (u8, &str, &text_positioning::Run)> {
        self.pages.iter().flatten().flat_map(|band| {
            band.runs.iter().flat_map(|run| {
                run.shaped.iter().filter_map(|piece| {
                    piece
                        .positioned
                        .as_deref()
                        .map(|positioned| (piece.slot, piece.text.as_str(), positioned))
                })
            })
        })
    }
}

/// Parse a slot template into pieces, substituting the static tokens.
/// Control characters (a slot is one line) become spaces. Unknown `{tokens}`
/// and unbalanced braces stay literal.
fn parse_template(template: &str, values: &TokenValues) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let token = after
            .find('}')
            .map(|close| (&after[..close], &after[close + 1..]));
        let piece = match token {
            Some(("page", tail)) => Some((Some(Piece::Page), tail)),
            Some(("pages", tail)) => Some((Some(Piece::Pages), tail)),
            Some(("section", tail)) => Some((Some(Piece::Section), tail)),
            Some(("chapter", tail)) => Some((Some(Piece::Chapter), tail)),
            Some(("title", tail)) => {
                text.push_str(&values.title);
                Some((None, tail))
            }
            Some(("author", tail)) => {
                text.push_str(&values.author);
                Some((None, tail))
            }
            Some(("date", tail)) => {
                text.push_str(&values.date);
                Some((None, tail))
            }
            _ => None,
        };
        match piece {
            Some((dynamic, tail)) => {
                if let Some(dynamic) = dynamic {
                    if !text.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(dynamic);
                }
                rest = tail;
            }
            None => {
                text.push('{');
                rest = after;
            }
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    for piece in &mut pieces {
        if let Piece::Text(text) = piece
            && text.chars().any(char::is_control)
        {
            *text = text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
        }
    }
    // A slot that expands to nothing but whitespace draws nothing.
    let blank = pieces
        .iter()
        .all(|piece| matches!(piece, Piece::Text(text) if text.trim().is_empty()));
    if blank { Vec::new() } else { pieces }
}

fn expand(pieces: &[Piece], page: usize, pages: usize, context: &PageContext) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Page => out.push_str(&page.to_string()),
            Piece::Pages => out.push_str(&pages.to_string()),
            Piece::Section => out.push_str(&context.section),
            Piece::Chapter => out.push_str(&context.chapter),
        }
    }
    out
}

/// `YYYY-MM-DD` (UTC) for `{date}`.
fn iso_date(epoch_seconds: u64) -> String {
    let [year, month, day, ..] = crate::pdfa::date_components(epoch_seconds);
    format!("{year:04}-{month:02}-{day:02}")
}

fn nonempty(slot: Option<&String>) -> Option<&str> {
    slot.map(String::as_str).filter(|slot| !slot.is_empty())
}

/// Resolve the effective chrome for a render, or `None` when nothing draws.
///
/// `page_numbers` is sugar for `footer.center = "{page}"` when the footer
/// center slot is empty. A band the caller configured explicitly must fit its
/// margin (a render error names the fix); the footer produced purely by the
/// `page_numbers` sugar keeps the historical folio's lenient placement.
pub(super) fn resolve(
    doc: &Document,
    opts: &PdfOptions,
    faces: &Faces,
    page: PageGeom,
) -> crate::Result<Option<RunningSpec>> {
    resolve_with_chapters(doc, opts, faces, page, &super::language::EMPTY)
}

pub(super) fn resolve_with_chapters(
    doc: &Document,
    opts: &PdfOptions,
    faces: &Faces,
    page: PageGeom,
    context: &super::language::Context,
) -> crate::Result<Option<RunningSpec>> {
    let running = &opts.running;
    let sugar = opts.page_numbers && nonempty(running.footer.center.as_ref()).is_none();
    if running.is_empty() && !sugar {
        return Ok(None);
    }
    let values = TokenValues {
        title: opts
            .title
            .clone()
            .filter(|title| !title.is_empty())
            .or_else(|| crate::html::first_heading_text(doc))
            .unwrap_or_default(),
        author: opts.author.clone().unwrap_or_default(),
        date: opts
            .metadata_epoch_seconds
            .map(iso_date)
            .unwrap_or_default(),
    };
    // Source identities are lookup-only and are never serialized or iterated
    // to determine heading order. Ordinary templates retain the count-only
    // path and do not walk or retain any heading titles.
    let uses_headings = [
        running.header.left.as_deref(),
        running.header.center.as_deref(),
        running.header.right.as_deref(),
        running.footer.left.as_deref(),
        running.footer.center.as_deref(),
        running.footer.right.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|template| {
        parse_template(template, &values)
            .iter()
            .any(|piece| matches!(piece, Piece::Section | Piece::Chapter))
    });
    let headings = if uses_headings {
        SourceHeadings::from_document_with_chapters(doc, context)
    } else {
        SourceHeadings::default()
    };
    let size = opts.type_scale().body * SIZE_RATIO;
    let font = faces.get(F_BODY);
    let upem = if font.units_per_em == 0 {
        1000.0
    } else {
        f32::from(font.units_per_em)
    };
    let ascent = (f32::from(font.ascent) / upem * size).max(0.0);
    let descent = (-f32::from(font.descent) / upem * size).max(0.0);

    let mut bands = Vec::with_capacity(2);
    let mut images = Images::default();
    if !running.header.is_empty() {
        let offset = (page.top / 2.0).max(MIN_EDGE_OFFSET_PT);
        // Cap height hangs from the band midline toward the body, mirroring
        // the footer baseline that sits on its midline.
        let baseline = page.height - offset - ascent * 0.7;
        let text_bottom = baseline - descent;
        let rule_y = running.header.rule.then_some(text_bottom - RULE_GAP_PT);
        let lowest = rule_y.map_or(text_bottom, |y| y - RULE_WIDTH_PT / 2.0);
        let needed = page.height - lowest;
        let mut band = band_spec(
            BandKind::Header,
            &running.header,
            None,
            &values,
            &headings,
            baseline,
            rule_y,
        );
        if ((!band.empty_context && running.header.image.is_none())
            || band.rule_y.is_some()
            || band.slots.iter().any(|slot| !slot.is_empty()))
            && (needed > page.top || baseline + ascent > page.height)
        {
            return Err(does_not_fit("header", "top", page.top, needed));
        }
        if let Some(image) = &running.header.image {
            band.image = Some(resolve_image(
                image,
                &band,
                opts,
                page,
                size,
                ascent,
                descent,
                &mut images,
            )?);
        }
        bands.push(band);
    }
    if !running.footer.is_empty() || sugar {
        let baseline = (page.bottom / 2.0).max(MIN_EDGE_OFFSET_PT);
        let text_top = baseline + ascent;
        let rule_y = running.footer.rule.then_some(text_top + RULE_GAP_PT);
        let highest = rule_y.map_or(text_top, |y| y + RULE_WIDTH_PT / 2.0);
        let explicit = !running.footer.is_empty();
        let center = sugar.then_some("{page}");
        let mut band = band_spec(
            BandKind::Footer,
            &running.footer,
            center,
            &values,
            &headings,
            baseline,
            rule_y,
        );
        if explicit
            && ((!band.empty_context && running.footer.image.is_none())
                || band.rule_y.is_some()
                || band.slots.iter().any(|slot| !slot.is_empty()))
            && (highest > page.bottom || baseline - descent < 0.0)
        {
            return Err(does_not_fit("footer", "bottom", page.bottom, highest));
        }
        if let Some(image) = &running.footer.image {
            band.image = Some(resolve_image(
                image,
                &band,
                opts,
                page,
                size,
                ascent,
                descent,
                &mut images,
            )?);
        }
        bands.push(band);
    }
    // A band whose slots all expand to nothing and that has no rule draws
    // nothing; drop it so it neither marks content nor costs bytes.
    bands.retain(|band| {
        band.rule_y.is_some()
            || band.image.is_some()
            || band.slots.iter().any(|slot| !slot.is_empty())
    });
    if bands.is_empty() {
        return Ok(None);
    }
    Ok(Some(RunningSpec {
        bands,
        images,
        skip_first_page: running.skip_first_page,
        size,
        headings,
    }))
}

fn band_spec(
    kind: BandKind,
    band: &PdfRunningBand,
    center_override: Option<&str>,
    values: &TokenValues,
    headings: &SourceHeadings,
    baseline: f32,
    rule_y: Option<f32>,
) -> BandSpec {
    let has_section = !headings.ordered.is_empty();
    let has_chapter =
        !headings.chapters.is_empty() || headings.ordered.iter().any(|heading| heading.level == 1);
    let slot = |template: Option<&str>| {
        let mut pieces = template.map_or_else(Vec::new, |t| parse_template(t, values));
        let original_len = pieces.len();
        pieces.retain(|piece| match piece {
            Piece::Section => has_section,
            Piece::Chapter => has_chapter,
            _ => true,
        });
        let removed_context = original_len != pieces.len();
        // A token that can never have a value must not reserve a margin band
        // or embed glyphs. Keep existing static-template admission unchanged.
        if removed_context
            && pieces
                .iter()
                .all(|piece| matches!(piece, Piece::Text(text) if text.trim().is_empty()))
        {
            pieces.clear();
        }
        (pieces, removed_context)
    };
    let slots = [
        slot(nonempty(band.left.as_ref())),
        slot(center_override.or_else(|| nonempty(band.center.as_ref()))),
        slot(nonempty(band.right.as_ref())),
    ];
    let empty_context =
        slots.iter().any(|(_, removed)| *removed) && slots.iter().all(|(slot, _)| slot.is_empty());
    BandSpec {
        kind,
        slots: slots.map(|(pieces, _)| pieces),
        empty_context,
        baseline,
        rule_y,
        image: None,
    }
}

/// Resolve a logo from the same bounded, host-owned assets used by body
/// images. An explicitly requested logo must never silently disappear.
#[allow(clippy::too_many_arguments)]
fn resolve_image(
    requested: &PdfRunningImage,
    band: &BandSpec,
    opts: &PdfOptions,
    page: PageGeom,
    size: f32,
    ascent: f32,
    descent: f32,
    images: &mut Images,
) -> crate::Result<ImagePlacement> {
    let dest = requested.dest.trim();
    if dest.is_empty() || dest.len() > 4096 || requested.height_pt == Some(0) {
        return Err(RenderError::InvalidInput(
            "pdf_running_image_invalid: a running image needs a nonempty destination of at most \
             4096 UTF-8 bytes and a positive height in points"
                .into(),
        ));
    }
    let mut matching = opts
        .image_assets
        .iter()
        .filter(|asset| asset.destination.trim() == dest);
    let asset = matching.next().ok_or_else(|| {
        RenderError::InvalidInput(format!(
            "pdf_running_image_missing: no asset for running image {dest:?}; supply it with \
         --pdf-image DEST=PATH, PdfOptions.image_assets, or pdfImages"
        ))
    })?;
    if matching.any(|other| other.bytes != asset.bytes) {
        return Err(RenderError::InvalidInput(format!(
            "pdf_running_image_conflict: running image {dest:?} has different payloads for the \
             same destination; supply one unambiguous asset"
        )));
    }
    let image = parse_pdf_image_asset(dest, &asset.bytes).ok_or_else(|| {
        RenderError::InvalidInput(format!(
            "pdf_running_image_unsupported: running image {dest:?} is not a supported bounded \
             PNG, JPEG or SVG asset; supply valid image bytes"
        ))
    })?;
    let (lower, upper, name, margin) = match band.kind {
        BandKind::Header => (
            band.rule_y.map_or(page.height - page.top, |y| {
                (y + RULE_WIDTH_PT / 2.0 + RULE_GAP_PT).max(page.height - page.top)
            }),
            page.height,
            "header",
            "top",
        ),
        BandKind::Footer => (
            0.0,
            band.rule_y.map_or(page.bottom, |y| {
                (y - RULE_WIDTH_PT / 2.0 - RULE_GAP_PT).min(page.bottom)
            }),
            "footer",
            "bottom",
        ),
    };
    let available_height = upper - lower;
    if !available_height.is_finite() || available_height <= 0.0 {
        return Err(does_not_fit(
            name,
            margin,
            available_height.max(0.0),
            size * 0.75,
        ));
    }
    let has_text = band.slots.iter().any(|slot| !slot.is_empty());
    let side = match requested.position {
        PdfRunningImagePosition::Left => 0,
        PdfRunningImagePosition::Right => 2,
    };
    let same_side_gap = if band.slots[side].is_empty() {
        0.0
    } else {
        IMAGE_TEXT_GAP_PT
    };
    let mut max_width = (page.content_w
        * if has_text {
            SIDE_SHARE_WITH_CENTER
        } else {
            1.0
        }
        - same_side_gap)
        .max(0.0);
    if !band.slots[1].is_empty() {
        // Keep at least an em for a centered folio/title even on a narrow
        // custom page; its reservation is symmetric around the page center.
        max_width = max_width
            .min(((page.content_w - size - 2.0 * SLOT_GAP_PT) / 2.0 - same_side_gap).max(0.0));
    }
    let (display_w, display_h) = image.display_dimensions();
    let aspect = display_w as f32 / display_h.max(1) as f32;
    let height = requested
        .height_pt
        .map_or(size * 0.75, f32::from)
        .min(available_height)
        .min(max_width / aspect);
    let width = height * aspect;
    // PDF coordinates are emitted in hundredths of a point. A fitted box
    // below that precision can become a zero-area clip and silently hide an
    // explicitly requested logo, especially with extreme aspect ratios.
    if !height.is_finite() || height < 0.01 || !width.is_finite() || width < 0.01 {
        return Err(RenderError::InvalidInput(format!(
            "pdf_running_image_invalid: running {name} image {dest:?} must fit with both \
             dimensions at least 0.01pt; increase its height, page width or {margin} margin, \
             or supply artwork with a less extreme aspect ratio"
        )));
    }
    let center_y = band.baseline + (ascent - descent) / 2.0;
    let y = (center_y - height / 2.0).clamp(lower, (upper - height).max(lower));
    let x = if side == 0 {
        page.left
    } else {
        page.left + page.content_w - width
    };
    let index = images.0.len();
    images.0.push(Rc::new(ImageLine {
        image,
        alt: String::new(),
        formula: false,
        link: None,
        marker_size: None,
        width_pt: width,
        height_pt: height,
    }));
    Ok(ImagePlacement {
        index,
        side,
        x,
        y,
        width,
        height,
    })
}

fn does_not_fit(band: &str, side: &str, margin: f32, needed: f32) -> RenderError {
    RenderError::InvalidInput(format!(
        "pdf_running_{band}_does_not_fit: the running {band} needs {needed:.1}pt but the {side} \
         margin is {margin:.1}pt; increase the {side} margin (CLI --margin-{side}-pt, native \
         config margin_{side}_pt, MCP page.margins.{side}Pt, or PageStyle margins) or remove \
         the {band} (--pdf-{band}-* flags / PdfOptions.running.{band})"
    ))
}

impl RunningSpec {
    /// Source-level shaping preflight, before truncation and page expansion.
    /// Static title/author/date tokens have already been resolved. A sample
    /// folio keeps adjacent literal text in its actual source context without
    /// requiring a second pagination pass merely to report render warnings.
    pub(super) fn visit_positioning_sources(&self, faces: &Faces, mut visit: impl FnMut(u8, &str)) {
        for slot in self.bands.iter().flat_map(|band| &band.slots) {
            let section = slot.iter().any(|piece| matches!(piece, Piece::Section));
            let chapter = slot.iter().any(|piece| matches!(piece, Piece::Chapter));
            let mut context = PageContext::default();
            let mut scan = |context: &PageContext| {
                for (font, source) in
                    fallback_slot_runs(faces, F_BODY, &expand(slot, 1, 1, context))
                {
                    visit(font, &source);
                }
            };
            scan(&context);
            if chapter {
                for title in self.headings.chapters.values() {
                    context.chapter = Rc::clone(title);
                    scan(&context);
                }
                context = PageContext::default();
            }
            if section || chapter {
                for heading in &self.headings.ordered {
                    // A static slot is checked once; a chapter-only slot
                    // changes only at H1. Validate one source at a time so a
                    // long carried title is never retained per section.
                    if section || (self.headings.chapters.is_empty() && heading.level == 1) {
                        context.enter(heading);
                        scan(&context);
                    }
                }
            }
        }
        for image in &self.images.0 {
            let mut sources = Vec::new();
            super::collect_svg_image_text(&image.image, &mut sources);
            for (slot, source) in sources {
                visit(slot, &source);
            }
        }
    }

    /// Resolve heading context with the emitter's final page walk, before
    /// collecting subset glyphs. A page uses its first source heading's pair;
    /// later headings update the state carried to the next page. With no new
    /// heading it keeps the previous pair, and front matter remains blank.
    pub(super) fn layout_document_pages(
        &self,
        faces: &Faces,
        page: PageGeom,
        lines: &[Line],
        plan: Option<&PageBreakPlan>,
    ) -> ChromePages {
        if self.headings.ordered.is_empty() && self.headings.chapters.is_empty() {
            return self.layout_pages(faces, page, super::count_pages_with(lines, page, plan));
        }
        let mut contexts = Vec::new();
        let mut context = PageContext::default();
        let mut chapter_scope = 0;
        let mut start = 0;
        let mut emitted_any = false;
        let notes = PageNotes::scan(lines);
        while let Some(placed) = next_placed_page(
            lines,
            &mut start,
            page,
            &mut emitted_any,
            plan,
            notes.as_ref(),
        ) {
            let mut first = None;
            let mut first_scope = None;
            let mut first_heading = false;
            for positioned in placed {
                if let Some(scope) = super::chapters::body_scope(positioned.line)
                    && let Some(title) = self.headings.chapters.get(&scope)
                {
                    if scope != chapter_scope {
                        context.section = Rc::from("");
                        context.chapter = Rc::clone(title);
                        chapter_scope = scope;
                    }
                    first_scope.get_or_insert(scope);
                    first.get_or_insert_with(|| context.clone());
                }
                if let Some(heading) = self.headings.for_line(positioned.line) {
                    context.enter(heading);
                    if !first_heading
                        && first_scope.is_none_or(|scope| scope == heading.chapter_scope)
                    {
                        first = Some(context.clone());
                        first_heading = true;
                    }
                }
            }
            contexts.push(first.unwrap_or_else(|| context.clone()));
        }
        self.layout_contexts(faces, page, contexts.len(), &contexts)
    }

    /// Expand and fit every page's chrome. `page_count` must be the count
    /// the emitter will produce (same lines, geometry and break plan).
    pub(super) fn layout_pages(
        &self,
        faces: &Faces,
        page: PageGeom,
        page_count: usize,
    ) -> ChromePages {
        self.layout_contexts(faces, page, page_count, &[])
    }

    fn layout_contexts(
        &self,
        faces: &Faces,
        page: PageGeom,
        page_count: usize,
        contexts: &[PageContext],
    ) -> ChromePages {
        let ellipsis = if faces.get(F_BODY).glyph_index('\u{2026}') != 0 {
            "\u{2026}"
        } else {
            "..."
        };
        let fitter = Fitter {
            faces,
            size: self.size,
            ellipsis,
        };
        let mut pages = Vec::with_capacity(page_count);
        let mut failure = None;
        let empty = PageContext::default();
        for page_idx in 0..page_count {
            if page_idx == 0 && self.skip_first_page {
                pages.push(Vec::new());
                continue;
            }
            let bands = self
                .bands
                .iter()
                .filter_map(|band| {
                    let runs = match fitter.fit_band(
                        band,
                        page_idx + 1,
                        page_count,
                        page,
                        contexts.get(page_idx).unwrap_or(&empty),
                    ) {
                        Ok(runs) => runs,
                        Err(reason) => {
                            failure.get_or_insert(reason);
                            Vec::new()
                        }
                    };
                    let paint = BandPaint {
                        kind: band.kind,
                        baseline: band.baseline,
                        rule_y: band.rule_y,
                        runs,
                        image: band.image,
                    };
                    let contextual = band
                        .slots
                        .iter()
                        .flatten()
                        .any(|piece| matches!(piece, Piece::Section | Piece::Chapter));
                    // Before a first heading, a heading-only slot paints no
                    // band. Static templates retain their existing artifacts,
                    // including a slot whose fitted text becomes empty.
                    if contextual
                        && paint.rule_y.is_none()
                        && paint.image.is_none()
                        && paint.runs.is_empty()
                    {
                        None
                    } else {
                        Some(paint)
                    }
                })
                .collect();
            pages.push(bands);
        }
        ChromePages {
            images: if page_count == 0 || (page_count == 1 && self.skip_first_page) {
                Images::default()
            } else {
                self.images.clone()
            },
            pages,
            size: self.size,
            left: page.left,
            content_w: page.content_w,
            failure,
        }
    }
}

struct Fitter<'a> {
    faces: &'a Faces,
    size: f32,
    ellipsis: &'static str,
}

impl Fitter<'_> {
    /// Per-face pieces of `text` with their widths.
    fn pieces(&self, text: &str) -> Vec<(u8, String, f32)> {
        fallback_slot_runs(self.faces, F_BODY, text)
            .into_iter()
            .map(|(slot, piece)| {
                let width = self.faces.shaped_width_points(slot, &piece, self.size);
                (slot, piece, width)
            })
            .collect()
    }

    fn width(&self, text: &str) -> f32 {
        self.pieces(text).iter().map(|(_, _, width)| width).sum()
    }

    fn fit_band(
        &self,
        band: &BandSpec,
        page_no: usize,
        pages: usize,
        page: PageGeom,
        context: &PageContext,
    ) -> Result<Vec<ChromeRun>, String> {
        let texts: [String; 3] =
            std::array::from_fn(|i| expand(&band.slots[i], page_no, pages, context));
        let mut natural = [0.0; 3];
        let mut directional: [Option<(Direction, Vec<ChromePiece>)>; 3] =
            std::array::from_fn(|_| None);
        // Natural measurement and every speculative shortened prefix spend
        // the same allowance. Truncation cannot multiply OpenType work by
        // starting a fresh transaction for each candidate.
        let mut budgets: [ShapeBudget; 3] = std::array::from_fn(|_| ShapeBudget::new());
        for i in 0..3 {
            if super::bidi::needed(&texts[i]) {
                // Admit the complete expanded source before fitting. A long
                // prefix cannot conceal an unsupported script or control in
                // the portion that an ellipsis would otherwise hide.
                let paragraph = BidiParagraph::with_auto_direction(&texts[i])
                    .map_err(|error| format!("PDF bidirectional text: {error}"))?;
                let direction = paragraph.base_direction();
                let (segments, width) = super::bidi::single_line(
                    &texts[i],
                    F_BODY,
                    self.size,
                    self.faces,
                    Some(direction),
                    &mut budgets[i],
                )?;
                natural[i] = width;
                directional[i] = Some((
                    direction,
                    segments.into_iter().map(ChromePiece::from).collect(),
                ));
            } else if !texts[i].is_empty() {
                natural[i] = self.width(&texts[i]);
            }
        }
        let present: [bool; 3] = std::array::from_fn(|i| !texts[i].is_empty());
        let mut budget_natural = natural;
        let mut budget_present = present;
        let mut image_reserve = [0.0; 3];
        if let Some(image) = band.image {
            let reserve = image.width
                + if present[image.side] {
                    IMAGE_TEXT_GAP_PT
                } else {
                    0.0
                };
            image_reserve[image.side] = reserve;
            budget_natural[image.side] += reserve;
            budget_present[image.side] = true;
        }
        let mut limits = slot_limits(budget_natural, budget_present, page.content_w.max(0.0));
        for i in [0, 2] {
            limits[i] = (limits[i] - image_reserve[i]).max(0.0);
        }
        let mut runs = Vec::with_capacity(3);
        for i in 0..3 {
            if !present[i] {
                continue;
            }
            let (text, width, shaped) = if let Some((direction, shaped)) = directional[i].take() {
                if natural[i] <= limits[i] {
                    (texts[i].clone(), natural[i], shaped)
                } else {
                    match self.truncate_directional(
                        &texts[i],
                        &shaped,
                        direction,
                        limits[i],
                        &mut budgets[i],
                    )? {
                        Some(fitted) => fitted,
                        None => continue,
                    }
                }
            } else if natural[i] <= limits[i] {
                (texts[i].clone(), natural[i], Vec::new())
            } else {
                match self.truncate(&texts[i], limits[i]) {
                    Some((text, width)) => (text, width, Vec::new()),
                    None => continue,
                }
            };
            let x = match i {
                0 => page.left + image_reserve[0],
                1 => page.left + (page.content_w - width) / 2.0,
                _ => page.left + page.content_w - width - image_reserve[2],
            };
            let pieces = if shaped.is_empty() {
                self.pieces(&text)
            } else {
                Vec::new()
            };
            runs.push(ChromeRun {
                x,
                width,
                text,
                pieces,
                shaped,
            });
        }
        Ok(runs)
    }

    /// Retain whole shaping clusters, then shape the actual shortened source
    /// again: Arabic joining at its new end may select different glyphs. The
    /// generated ellipsis keeps the existing face policy and is positioned at
    /// the logical end, outside the strict source repertoire of the bidi API.
    fn truncate_directional(
        &self,
        text: &str,
        original: &[ChromePiece],
        direction: Direction,
        limit: f32,
        budget: &mut ShapeBudget,
    ) -> Result<Option<(String, f32, Vec<ChromePiece>)>, String> {
        let tail = self.pieces(self.ellipsis);
        let tail_width: f32 = tail.iter().map(|(_, _, width)| width).sum();
        if tail_width > limit {
            return Ok(None);
        }
        let boundaries: Vec<usize> = original
            .iter()
            .scan(0usize, |offset, piece| {
                let start = *offset;
                *offset += piece.text.len();
                Some(start)
            })
            .collect();
        let mut candidate = |count: usize| -> Result<(String, f32, Vec<ChromePiece>), String> {
            let end = boundaries.get(count).copied().unwrap_or(text.len());
            let prefix = text[..end].trim_end();
            let (segments, width) = if prefix.is_empty() {
                (Vec::new(), 0.0)
            } else {
                super::bidi::single_line(
                    prefix,
                    F_BODY,
                    self.size,
                    self.faces,
                    Some(direction),
                    budget,
                )?
            };
            let rtl = direction == Direction::RightToLeft;
            let mut shaped: Vec<ChromePiece> = segments
                .into_iter()
                .map(|seg| {
                    let mut piece = ChromePiece::from(seg);
                    if rtl {
                        piece.x += tail_width;
                    }
                    piece
                })
                .collect();
            let mut x = if rtl { 0.0 } else { width };
            for (slot, text, width) in &tail {
                shaped.push(ChromePiece {
                    x,
                    slot: *slot,
                    text: text.clone(),
                    width: *width,
                    positioned: None,
                });
                x += width;
            }
            Ok((
                format!("{prefix}{}", self.ellipsis),
                width + tail_width,
                shaped,
            ))
        };
        let (mut lo, mut hi) = (0usize, boundaries.len().saturating_sub(1));
        let mut probe = 1usize;
        while probe < hi {
            if candidate(probe)?.1 <= limit {
                lo = probe;
                probe = probe.saturating_mul(2);
            } else {
                hi = probe - 1;
                break;
            }
        }
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if candidate(mid)?.1 <= limit {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        loop {
            let fitted = candidate(lo)?;
            if fitted.1 <= limit {
                return Ok(Some(fitted));
            }
            let Some(previous) = lo.checked_sub(1) else {
                return Ok(None);
            };
            lo = previous;
        }
    }

    /// Longest prefix (at a cluster boundary, so a combining mark never
    /// loses its base; trailing spaces trimmed) that fits `limit` with an
    /// ellipsis appended; `None` when not even the ellipsis fits.
    fn truncate(&self, text: &str, limit: f32) -> Option<(String, f32)> {
        let boundaries: Vec<usize> = text_composition::source_clusters(text)
            .scan(0usize, |offset, cluster| {
                let start = *offset;
                *offset += cluster.len();
                Some(start)
            })
            .collect();
        let candidate = |chars: usize| -> String {
            let end = boundaries.get(chars).copied().unwrap_or(text.len());
            let mut out = text[..end].trim_end().to_string();
            out.push_str(self.ellipsis);
            out
        };
        // Width grows (almost) monotonically with the prefix length: binary
        // search the longest fitting prefix, then step down past any kerning
        // wobble so the result is guaranteed to fit. Gallop first so a huge
        // value (a long first heading as `{title}`) costs shaping in
        // proportion to what fits the band, not to the whole value, on every
        // page.
        let (mut lo, mut hi) = (0usize, boundaries.len().saturating_sub(1));
        let mut probe = 1usize;
        while probe < hi {
            if self.width(&candidate(probe)) <= limit {
                lo = probe;
                probe = probe.saturating_mul(2);
            } else {
                hi = probe - 1;
                break;
            }
        }
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.width(&candidate(mid)) <= limit {
                lo = mid
            } else {
                hi = mid - 1
            }
        }
        loop {
            let fitted = candidate(lo);
            let width = self.width(&fitted);
            if width <= limit {
                return Some((fitted, width));
            }
            lo = lo.checked_sub(1)?;
        }
    }
}

/// Maximum width per slot (left, center, right) for one band on one page.
///
/// With a center slot, each side may take up to 40% of the content width and
/// the center gets the remainder of a symmetric reservation, so it stays
/// centered on the page. Without one, the two sides share the width, and a
/// short side lends its slack to a long one.
fn slot_limits(natural: [f32; 3], present: [bool; 3], width: f32) -> [f32; 3] {
    let [left, _, right] = natural;
    if present[1] {
        let cap = width * SIDE_SHARE_WITH_CENTER;
        let side = if present[0] { left.min(cap) } else { 0.0 }.max(if present[2] {
            right.min(cap)
        } else {
            0.0
        });
        let gaps = if present[0] || present[2] {
            2.0 * SLOT_GAP_PT
        } else {
            0.0
        };
        [cap, (width - 2.0 * side - gaps).max(0.0), cap]
    } else if present[0] && present[2] {
        let room = (width - SLOT_GAP_PT).max(0.0);
        let half = room / 2.0;
        if left + right <= room {
            [left, 0.0, right]
        } else if left <= half {
            [left, 0.0, room - left]
        } else if right <= half {
            [room - right, 0.0, right]
        } else {
            [half, 0.0, half]
        }
    } else {
        [width, width, width]
    }
}

/// Paint one page's chrome. Each band is one pagination artifact.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_page(
    body: &mut String,
    annots: &mut Vec<LinkAnnotation>,
    current_fill: &mut Fill,
    owner_mcid: usize,
    chrome: &ChromePages,
    page_idx: usize,
    image_index: &BTreeMap<&str, usize>,
    page_resources: &mut SvgPageResources<'_>,
    subsets: &[EmbeddedFace<'_>],
    subset_lookup: &EmbeddedFaceLookup,
    faces: &Faces,
    shaped_cache: &ShapedRunCache,
    palette: &Palette,
) {
    let Some(bands) = chrome.pages.get(page_idx) else {
        return;
    };
    for band in bands {
        body.push_str(band.kind.marker());
        if let Some(rule_y) = band.rule_y {
            append_rgb_stroke_line_operator(
                body,
                palette.rule,
                RULE_WIDTH_PT,
                chrome.left,
                rule_y,
                chrome.left + chrome.content_w,
            );
        }
        if let Some(placement) = band.image {
            let image = &chrome.images.0[placement.index];
            // The fitted box is a hard clip, even for SVG artwork with shapes
            // outside its viewBox. Save/restore also keeps its color and alpha
            // state from leaking into neighbouring text or subsequent bands.
            body.push_str("q\n");
            append_svg_text_viewport_clip(
                body,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
            );
            if image.image.vector.is_some() {
                // SVG anchors are decorative here: never create annotations
                // without a structure-tree owner inside a pagination artifact.
                let mut decorative_links = Vec::new();
                draw_svg_image(
                    body,
                    &mut decorative_links,
                    image,
                    placement.x,
                    placement.y,
                    image_index,
                    page_resources,
                    subsets,
                    subset_lookup,
                    faces,
                    shaped_cache,
                );
            } else if let Some(index) = image_index.get(image.image.key.as_str()) {
                append_oriented_image_xobject_do(
                    body,
                    *index,
                    image.image.orientation(),
                    placement.width,
                    placement.height,
                    placement.x,
                    placement.y,
                );
            }
            body.push_str("Q\n");
        }
        for run in &band.runs {
            if !run.shaped.is_empty() {
                // One logical source belongs to the entire slot, even when
                // its glyphs and generated ellipsis paint in visual order.
                append_actual_text_start(body, &run.text);
                for piece in &run.shaped {
                    let seg = Seg {
                        x: run.x + piece.x,
                        slot: piece.slot,
                        text_hash: seg_text_hash(&piece.text),
                        text: piece.text.clone(),
                        link: None,
                        fill: Fill::Muted,
                        strike: false,
                        task: None,
                        list_label: false,
                        note_spans: crate::pdf::note_tags::Spans::default(),
                        width: piece.width,
                        expansion_permille: 0,
                        positioned: piece.positioned.clone(),
                    };
                    draw_seg(
                        body,
                        annots,
                        current_fill,
                        owner_mcid,
                        &seg,
                        chrome.size,
                        band.baseline,
                        subsets,
                        subset_lookup,
                        faces,
                        shaped_cache,
                        palette,
                    );
                }
                body.push_str("EMC\n");
                continue;
            }
            let mut x = run.x;
            for (slot, text, width) in &run.pieces {
                let seg = Seg {
                    x,
                    slot: *slot,
                    text_hash: seg_text_hash(text),
                    text: text.clone(),
                    link: None,
                    fill: Fill::Muted,
                    strike: false,
                    task: None,
                    list_label: false,
                    note_spans: crate::pdf::note_tags::Spans::default(),
                    width: *width,
                    expansion_permille: 0,
                    positioned: None,
                };
                draw_seg(
                    body,
                    annots,
                    current_fill,
                    owner_mcid,
                    &seg,
                    chrome.size,
                    band.baseline,
                    subsets,
                    subset_lookup,
                    faces,
                    shaped_cache,
                    palette,
                );
                x += width;
            }
        }
        body.push_str("EMC\n");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn values() -> TokenValues {
        TokenValues {
            title: "Widget Spec".into(),
            author: "Acme".into(),
            date: iso_date(1_700_000_000),
        }
    }

    fn expanded(template: &str, page: usize, pages: usize) -> String {
        expand(
            &parse_template(template, &values()),
            page,
            pages,
            &PageContext::default(),
        )
    }

    #[test]
    fn closed_token_set_expands_and_unknown_tokens_stay_literal() {
        assert_eq!(expanded("{page} / {pages}", 3, 12), "3 / 12");
        assert_eq!(
            expanded("{title} by {author}, {date}", 1, 1),
            "Widget Spec by Acme, 2023-11-14"
        );
        assert_eq!(expanded("{foo} {Page} {page", 2, 2), "{foo} {Page} {page");
        assert_eq!(expanded("{{page}}", 7, 9), "{7}");
        assert_eq!(expanded("}{", 1, 1), "}{");
        assert_eq!(expanded("", 1, 1), "");
    }

    #[test]
    fn substituted_values_are_not_reexpanded() {
        let values = TokenValues {
            title: "{page}".into(),
            author: String::new(),
            date: String::new(),
        };
        let pieces = parse_template("{title}", &values);
        assert_eq!(expand(&pieces, 5, 9, &PageContext::default()), "{page}");
    }

    #[test]
    fn heading_tokens_expand_once_and_are_blank_without_source_context() {
        let pieces = parse_template("{chapter} | {section} | {page}/{pages}", &values());
        assert_eq!(expand(&pieces, 3, 8, &PageContext::default()), " |  | 3/8");
        let context = PageContext {
            chapter: Rc::from("Guide {page}"),
            section: Rc::from("Use {chapter} & {pages}"),
        };
        assert_eq!(
            expand(&pieces, 3, 8, &context),
            "Guide {page} | Use {chapter} & {pages} | 3/8"
        );
    }

    #[test]
    fn source_heading_authority_excludes_notes_but_retains_real_notes_headings() {
        let doc = crate::parse_markdown(
            "# Book\n\n> ## Quoted section\n\n- ### Listed section\n\n\
             ## Notes\n\n[^n]: # Note chapter\n\n    ## Note section\n",
        );
        let headings = SourceHeadings::from_document(&doc);
        let actual: Vec<_> = headings
            .ordered
            .iter()
            .map(|heading| (heading.level, heading.title.as_ref()))
            .collect();
        assert_eq!(
            actual,
            [
                (1, "Book"),
                (2, "Quoted section"),
                (3, "Listed section"),
                (2, "Notes"),
            ]
        );
        assert_eq!(headings.indices.len(), 4);
    }

    #[test]
    fn heading_sources_preserve_complete_logical_text_without_control_characters() {
        let doc = Document {
            blocks: vec![Block::Heading {
                level: 2,
                inlines: vec![
                    crate::Inline::Strong(vec![crate::Inline::Text("Styled".into())]),
                    crate::Inline::HardBreak,
                    crate::Inline::Code("literal {pages}\tvalue\nend".into()),
                ],
            }],
        };
        let headings = SourceHeadings::from_document(&doc);
        assert_eq!(
            headings.ordered[0].title.as_ref(),
            "Styled literal {pages} value end"
        );
        let mut context = PageContext::default();
        context.enter(&headings.ordered[0]);
        assert!(context.chapter.is_empty());
        let pieces = parse_template("{section}", &values());
        assert_eq!(
            expand(&pieces, 1, 2, &context),
            "Styled literal {pages} value end"
        );
    }

    #[test]
    fn unavailable_heading_tokens_do_not_reserve_empty_margin_bands() {
        let mut opts = PdfOptions::default();
        opts.theme.page.margins.top_pt = 0.0;
        opts.theme.page.margins.bottom_pt = 0.0;
        opts.running.header.center = Some("{section}".into());
        opts.running.footer.center = Some("{chapter}".into());
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        assert!(
            resolve(&crate::parse_markdown("Only prose."), &opts, &faces, page)
                .unwrap()
                .is_none()
        );

        opts.running.header.center = Some("{chapter}".into());
        assert!(
            resolve(
                &crate::parse_markdown("## Section only"),
                &opts,
                &faces,
                page
            )
            .unwrap()
            .is_none()
        );

        opts.running.header.center = Some("{section}".into());
        assert!(
            resolve(
                &crate::parse_markdown("## Section only"),
                &opts,
                &faces,
                page
            )
            .is_err(),
            "real section text still requires space inside the header margin"
        );
    }

    #[test]
    fn shaping_preflight_visits_static_and_carried_chapter_text_only_when_it_changes() {
        let chapter = "A long chapter title ".repeat(80);
        let mut source = format!("# {chapter}\n\n");
        for index in 0..100 {
            source.push_str(&format!("## Section {index}\n\nBody.\n\n"));
        }
        let doc = crate::parse_markdown(&source);
        let mut opts = PdfOptions {
            title: Some("Static publication title".into()),
            ..PdfOptions::default()
        };
        opts.running.header.left = Some("{title}".into());
        opts.running.header.center = Some("{chapter}".into());
        opts.running.footer.center = Some("{section}".into());
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let spec = resolve(&doc, &opts, &faces, page).unwrap().unwrap();
        let mut static_visits = 0;
        let mut chapter_visits = 0;
        let mut section_visits = 0;
        spec.visit_positioning_sources(&faces, |_, text| {
            static_visits += usize::from(text == "Static publication title");
            chapter_visits += usize::from(text == chapter.trim());
            section_visits += usize::from(text.starts_with("Section "));
        });
        assert_eq!(static_visits, 1);
        // The H1 appears once in each dynamic slot, never once per later H2.
        assert_eq!(chapter_visits, 2);
        assert_eq!(section_visits, 100);
    }

    #[test]
    fn existing_empty_static_tokens_keep_their_explicit_margin_admission() {
        let mut opts = PdfOptions::default();
        opts.theme.page.margins.top_pt = 0.0;
        opts.running.header.center = Some("{date}".into());
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let error = resolve(&crate::parse_markdown("Body."), &opts, &faces, page)
            .unwrap_err()
            .to_string();
        assert!(error.contains("pdf_running_header_does_not_fit"));
    }

    #[test]
    fn static_slots_fitted_to_empty_text_keep_their_existing_band_artifact() {
        let mut opts = PdfOptions::default();
        opts.running.header.center = Some("A static caption".into());
        let faces = Faces::load(&opts).unwrap();
        let mut page = PageGeom::from_theme(&opts.theme);
        page.content_w = 0.001;
        let spec = resolve(&crate::parse_markdown("Body."), &opts, &faces, page)
            .unwrap()
            .unwrap();
        let chrome = spec.layout_pages(&faces, page, 1);
        assert_eq!(chrome.pages[0].len(), 1);
        assert!(chrome.pages[0][0].runs.is_empty());
    }

    #[test]
    fn controls_become_spaces_and_blank_slots_vanish() {
        assert_eq!(expanded("a\nb\tc", 1, 1), "a b c");
        let empty = TokenValues {
            title: String::new(),
            author: String::new(),
            date: String::new(),
        };
        assert!(parse_template("{title}", &empty).is_empty());
        assert!(parse_template("  ", &empty).is_empty());
        assert!(!parse_template("{page}", &empty).is_empty());
    }

    #[test]
    fn iso_date_is_utc_and_clamped() {
        assert_eq!(iso_date(0), "1970-01-01");
        assert_eq!(iso_date(1_700_000_000), "2023-11-14");
        assert_eq!(iso_date(u64::MAX), "9999-12-31");
    }

    fn chrome(md: &str, opts: &PdfOptions, pages: usize) -> ChromePages {
        let faces = Faces::load(opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let spec = resolve(&crate::parse_markdown(md), opts, &faces, page)
            .unwrap()
            .unwrap();
        spec.layout_pages(&faces, page, pages)
    }

    fn band_texts(chrome: &ChromePages, page_idx: usize, kind: BandKind) -> Vec<String> {
        chrome.pages[page_idx]
            .iter()
            .filter(|band| band.kind == kind)
            .flat_map(|band| band.runs.iter().map(|run| run.text.clone()))
            .collect()
    }

    #[test]
    fn default_options_resolve_to_nothing() {
        let opts = PdfOptions::default();
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let doc = crate::parse_markdown("# T");
        assert!(resolve(&doc, &opts, &faces, page).unwrap().is_none());
        // Slots that expand to nothing (no epoch for {date}) draw nothing either.
        let mut opts = PdfOptions::default();
        opts.running.footer.center = Some("{date}".into());
        opts.running.skip_first_page = true;
        assert!(resolve(&doc, &opts, &faces, page).unwrap().is_none());
    }

    #[test]
    fn every_page_gets_its_own_expansion_and_first_page_can_be_skipped() {
        let mut opts = PdfOptions {
            title: None,
            metadata_epoch_seconds: Some(1_700_000_000),
            ..Default::default()
        };
        opts.running.header.left = Some("{title}".into());
        opts.running.header.right = Some("{date}".into());
        opts.running.footer.center = Some("{page} / {pages}".into());
        let pages = chrome("# From The Heading\n\nBody.", &opts, 3);
        assert_eq!(
            band_texts(&pages, 0, BandKind::Header),
            ["From The Heading", "2023-11-14"]
        );
        for (idx, want) in ["1 / 3", "2 / 3", "3 / 3"].into_iter().enumerate() {
            assert_eq!(band_texts(&pages, idx, BandKind::Footer), [want]);
        }
        opts.running.skip_first_page = true;
        let pages = chrome("# H", &opts, 2);
        assert!(pages.pages[0].is_empty());
        assert_eq!(band_texts(&pages, 1, BandKind::Footer), ["2 / 2"]);
        let texts: Vec<&str> = pages.texts().map(|(_, text)| text).collect();
        assert!(texts.contains(&"2 / 2") && !texts.contains(&"1 / 2"));
    }

    #[test]
    fn page_numbers_sugar_fills_an_empty_footer_center_only() {
        let opts = PdfOptions {
            page_numbers: true,
            ..Default::default()
        };
        assert_eq!(
            band_texts(&chrome("x", &opts, 2), 1, BandKind::Footer),
            ["2"]
        );
        let mut explicit = opts.clone();
        explicit.running.footer.center = Some("p. {page}".into());
        assert_eq!(
            band_texts(&chrome("x", &explicit, 2), 1, BandKind::Footer),
            ["p. 2"]
        );
        let mut sides = opts;
        sides.running.footer.left = Some("L".into());
        assert_eq!(
            band_texts(&chrome("x", &sides, 1), 0, BandKind::Footer),
            ["L", "1"]
        );
    }

    #[test]
    fn overflowing_slots_are_ellipsized_within_their_limit_and_stay_apart() {
        let long = "An extraordinarily long running title that cannot possibly fit ".repeat(4);
        let mut opts = PdfOptions::default();
        opts.running.header.left = Some(long.clone());
        opts.running.header.center = Some(long.clone());
        opts.running.header.right = Some(long);
        let pages = chrome("x", &opts, 1);
        let page = PageGeom::from_theme(&opts.theme);
        let runs = &pages.pages[0][0].runs;
        assert_eq!(runs.len(), 3);
        for run in runs {
            assert!(run.text.ends_with('\u{2026}'), "{}", run.text);
            assert!(run.x >= page.left - 0.01);
            assert!(run.x + run.width <= page.left + page.content_w + 0.01);
        }
        assert!(runs[0].x + runs[0].width < runs[1].x);
        assert!(runs[1].x + runs[1].width < runs[2].x);
    }

    #[test]
    fn explicit_bands_must_fit_their_margins_but_the_legacy_folio_stays_lenient() {
        let mut opts = PdfOptions::default();
        opts.theme.page.margins.top_pt = 20.0;
        opts.theme.page.margins.bottom_pt = 20.0;
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let doc = crate::parse_markdown("x");
        let mut header = opts.clone();
        header.running.header.center = Some("H".into());
        let err = resolve(&doc, &header, &faces, page)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("pdf_running_header_does_not_fit")
                && err.contains("--margin-top-pt")
                && err.contains("margin_top_pt"),
            "{err}"
        );
        let mut footer = opts.clone();
        footer.running.footer.rule = true;
        let err = resolve(&doc, &footer, &faces, page)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("pdf_running_footer_does_not_fit")
                && err.contains("--margin-bottom-pt")
                && err.contains("margin_bottom_pt"),
            "{err}"
        );
        let legacy = PdfOptions {
            page_numbers: true,
            ..opts
        };
        assert!(resolve(&doc, &legacy, &faces, page).unwrap().is_some());
        // Default 72pt margins fit text, rules and both bands.
        let mut full = PdfOptions::default();
        full.running.header = PdfRunningBand {
            left: Some("a".into()),
            center: None,
            right: None,
            rule: true,
            image: None,
        };
        full.running.footer = PdfRunningBand {
            left: None,
            center: Some("b".into()),
            right: None,
            rule: true,
            image: None,
        };
        assert!(
            resolve(&doc, &full, &faces, PageGeom::from_theme(&full.theme))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn glyphs_the_body_face_lacks_use_the_fallback_faces() {
        // The GH #3 repertoire: the body faces lack some of these, the
        // bundled symbol face carries them.
        let symbols =
            "\u{2248} \u{2212} \u{2192} \u{21d2} \u{2260} \u{2264} \u{2211} \u{221a} \u{221e}";
        let mut opts = PdfOptions::default();
        opts.running.header.left = Some(format!("Sum {symbols} of (a\\b)"));
        let faces = Faces::load(&opts).unwrap();
        let fallback: Vec<char> = symbols
            .chars()
            .filter(|&c| faces.fallback_slot(F_BODY, c) == super::super::F_SYMBOL)
            .collect();
        assert!(!fallback.is_empty(), "fixture needs a fallback glyph");
        let pages = chrome("x", &opts, 1);
        let run = &pages.pages[0][0].runs[0];
        let joined: String = run
            .pieces
            .iter()
            .map(|(_, text, _)| text.as_str())
            .collect();
        assert_eq!(joined, run.text);
        for c in fallback {
            assert!(
                run.pieces
                    .iter()
                    .any(|(slot, text, _)| { *slot == super::super::F_SYMBOL && text.contains(c) }),
                "{c:?} not routed to the symbol face: {:?}",
                run.pieces
            );
        }
        let widths: f32 = run.pieces.iter().map(|(_, _, width)| width).sum();
        assert!((widths - run.width).abs() < 0.01);
        assert!(
            pages
                .texts()
                .any(|(slot, _)| slot == super::super::F_SYMBOL)
        );
    }

    #[test]
    fn a_huge_title_is_ellipsized_to_the_band() {
        let mut opts = PdfOptions {
            title: Some("Enormous title words ".repeat(20_000)),
            ..Default::default()
        };
        opts.running.header.left = Some("{title}".into());
        opts.running.header.right = Some("{page}".into());
        let pages = chrome("x", &opts, 3);
        let page = PageGeom::from_theme(&opts.theme);
        assert_eq!(pages.pages.len(), 3);
        for bands in &pages.pages {
            let runs = &bands[0].runs;
            assert!(runs[0].text.ends_with('\u{2026}'));
            assert!(runs[0].text.len() < 1_000, "{}", runs[0].text.len());
            assert!(runs[0].x + runs[0].width < runs[1].x);
            assert!(runs[1].x + runs[1].width <= page.left + page.content_w + 0.01);
        }
    }

    #[test]
    fn truncation_never_separates_a_combining_mark_from_its_base() {
        let mut opts = PdfOptions::default();
        opts.running.header.center = Some("e\u{301}".repeat(400));
        let pages = chrome("x", &opts, 1);
        let text = &pages.pages[0][0].runs[0].text;
        let body = text.strip_suffix('\u{2026}').expect("ellipsized");
        assert!(body.ends_with("e\u{301}"), "{text:?}");
    }

    #[test]
    fn slot_limits_keep_center_centered_and_lend_side_slack() {
        let w = 100.0;
        // Center only: full width.
        assert_eq!(slot_limits([0.0, 50.0, 0.0], [false, true, false], w)[1], w);
        // Center with a short left side reserves that width on both sides.
        let limits = slot_limits([10.0, 90.0, 0.0], [true, true, false], w);
        assert_eq!(limits[1], w - 2.0 * 10.0 - 2.0 * SLOT_GAP_PT);
        // Long sides cap at 40% each.
        let limits = slot_limits([90.0, 90.0, 90.0], [true, true, true], w);
        assert_eq!(limits[0], 40.0);
        assert!(limits[1] >= 0.0);
        // Two sides: the short one lends slack.
        let limits = slot_limits([10.0, 0.0, 200.0], [true, false, true], w);
        assert_eq!(limits, [10.0, 0.0, w - SLOT_GAP_PT - 10.0]);
    }

    fn logo_options(width: u32, height: u32) -> PdfOptions {
        let mut opts = PdfOptions::default();
        opts.image_assets.push(crate::PdfImageAsset {
            destination: "logo".into(),
            bytes: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
                 viewBox=\"0 0 {width} {height}\"><rect width=\"{width}\" height=\"{height}\"/></svg>"
            ).into_bytes(),
        });
        opts
    }

    #[test]
    fn logos_fit_margins_and_leave_all_text_slots_separate() {
        for (width, height) in [(100, 25), (1000, 1), (1, 1000)] {
            for position in [
                PdfRunningImagePosition::Left,
                PdfRunningImagePosition::Right,
            ] {
                for rule in [false, true] {
                    let mut opts = logo_options(width, height);
                    opts.theme.page.size.width_pt = 320.0;
                    opts.theme.page.margins.left_pt = 27.0;
                    opts.theme.page.margins.right_pt = 41.0;
                    opts.theme.page.margins.top_pt = 50.0;
                    opts.theme.page.margins.bottom_pt = 60.0;
                    for band in [&mut opts.running.header, &mut opts.running.footer] {
                        band.left = Some("Long left title ".repeat(20));
                        band.center = Some("{page} / {pages}".into());
                        band.right = Some("Long right title ".repeat(20));
                        band.rule = rule;
                        band.image = Some(PdfRunningImage {
                            dest: "logo".into(),
                            position,
                            height_pt: Some(u16::MAX),
                        });
                    }
                    let page = PageGeom::from_theme(&opts.theme);
                    let pages = chrome("x", &opts, 2);
                    for band in &pages.pages[0] {
                        let image = band.image.unwrap();
                        let (lower, upper) = match band.kind {
                            BandKind::Header => (page.height - page.top, page.height),
                            BandKind::Footer => (0.0, page.bottom),
                        };
                        assert!(image.y >= lower - 0.001);
                        assert!(image.y + image.height <= upper + 0.001);
                        assert!(image.x >= page.left - 0.001);
                        assert!(image.x + image.width <= page.left + page.content_w + 0.001);
                        let aspect = width as f32 / height as f32;
                        assert!((image.width / image.height / aspect - 1.0).abs() < 0.0001);
                        if let Some(y) = band.rule_y {
                            match band.kind {
                                BandKind::Header => assert!(image.y >= y + RULE_GAP_PT),
                                BandKind::Footer => {
                                    assert!(image.y + image.height <= y - RULE_GAP_PT)
                                }
                            }
                        }
                        // The centered folio remains centered on the original
                        // content rectangle; adding a logo never shifts it.
                        let center = band.runs.iter().find(|run| run.text == "1 / 2").unwrap();
                        assert!(
                            (center.x + center.width / 2.0 - page.left - page.content_w / 2.0)
                                .abs()
                                < 0.001
                        );
                        for pair in band.runs.windows(2) {
                            assert!(pair[0].x + pair[0].width <= pair[1].x + 0.001);
                        }
                        for run in &band.runs {
                            assert!(run.x >= page.left - 0.001);
                            assert!(run.x + run.width <= page.left + page.content_w + 0.001);
                            assert!(
                                run.x + run.width <= image.x + 0.001
                                    || image.x + image.width <= run.x + 0.001,
                                "logo {image:?} overlaps {run:?}",
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn image_only_bands_fit_small_margins_and_share_the_decoded_payload() {
        let mut opts = logo_options(40, 10);
        opts.theme.page.margins.top_pt = 4.0;
        opts.theme.page.margins.bottom_pt = 5.0;
        for band in [&mut opts.running.header, &mut opts.running.footer] {
            band.left = Some("{date}".into()); // expands to no text
            band.image = Some(PdfRunningImage {
                dest: "logo".into(),
                position: PdfRunningImagePosition::Left,
                height_pt: Some(100),
            });
        }
        let faces = Faces::load(&opts).unwrap();
        let page = PageGeom::from_theme(&opts.theme);
        let spec = resolve(&crate::parse_markdown("x"), &opts, &faces, page)
            .unwrap()
            .unwrap();
        let pages = spec.layout_pages(&faces, page, 300);
        assert_eq!(pages.images.0.len(), 2);
        assert!(Rc::ptr_eq(&spec.images.0[0], &pages.images.0[0]));
        assert_eq!(pages.pages[0][0].image.unwrap().height, 4.0);
        assert_eq!(pages.pages[299][1].image.unwrap().height, 5.0);
        assert!(pages.texts().next().is_none());
    }

    #[test]
    fn logo_with_page_number_sugar_still_requires_space_for_the_folio() {
        let mut opts = logo_options(40, 10);
        opts.theme.page.margins.bottom_pt = 4.0;
        opts.page_numbers = true;
        opts.running.footer.image = Some(PdfRunningImage {
            dest: "logo".into(),
            position: PdfRunningImagePosition::Right,
            height_pt: Some(2),
        });
        let faces = Faces::load(&opts).unwrap();
        let err = resolve(
            &crate::parse_markdown("x"),
            &opts,
            &faces,
            PageGeom::from_theme(&opts.theme),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("pdf_running_footer_does_not_fit"), "{err}");
    }

    #[test]
    fn logos_that_would_round_to_empty_pdf_clips_fail_explicitly() {
        for (width, height) in [(1, 10000), (100000, 1)] {
            let mut opts = logo_options(width, height);
            opts.running.header.rule = true;
            opts.running.header.image = Some(PdfRunningImage {
                dest: "logo".into(),
                position: PdfRunningImagePosition::Left,
                height_pt: None,
            });
            let faces = Faces::load(&opts).unwrap();
            let err = resolve(
                &crate::parse_markdown("x"),
                &opts,
                &faces,
                PageGeom::from_theme(&opts.theme),
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("pdf_running_image_invalid") && err.contains("0.01pt"),
                "{err}"
            );
        }
    }
}
