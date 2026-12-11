//! The Markdown document AST.
//!
//! Intentionally small and rendering-oriented: every variant maps to something
//! the HTML emitter and the PDF layout engine know how to typeset. The parser
//! produces this; the renderers consume it. Keeping the AST renderer-agnostic is
//! what lets the HTML and PDF outputs share one structural source of truth.

mod table_spans;
pub use table_spans::{TableCellSpan, TableSpanCursor, TableSpans};

/// A parsed Markdown document: a sequence of block-level elements.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Document {
    /// Top-level blocks in source order.
    pub blocks: Vec<Block>,
}

impl Document {
    /// Resolve footnotes into ordinary blocks followed by a numbered Notes section.
    ///
    /// This is the lossless endnote preparation SVG uses. PDF places notes at
    /// the foot of their page by default; rendering this prepared document to
    /// PDF keeps every note in the trailing Notes section instead. Note
    /// bodies retain their block structure, images, mathematics and inline styles.
    /// Body references determine first-use order, then note-to-note references
    /// are followed in that order. Unreferenced definitions follow in source order.
    /// Each definition is emitted once, even when references form a cycle.
    ///
    /// Duplicate identifiers use the first definition. Undefined references remain
    /// visible as `[^id]`. Citations are ordinary `[n]` text, not linked superscripts
    /// or page-bottom footnotes. The source AST is never modified. Documents without
    /// footnote syntax (including already prepared documents) are borrowed, so hosts
    /// can prepare once without cloning an ordinary document or duplicating notes.
    #[must_use]
    pub fn with_endnotes(&self) -> std::borrow::Cow<'_, Self> {
        crate::footnotes::for_pdf(self)
    }
}

/// A block-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// `# ` .. `###### ` ATX heading (level 1–6).
    Heading { level: u8, inlines: Vec<Inline> },
    /// A paragraph of inline content.
    Paragraph(Vec<Inline>),
    /// A fenced (``` or ~~~) or indented code block, with an optional info word.
    CodeBlock { lang: Option<String>, code: String },
    /// A block quote containing nested blocks.
    BlockQuote(Vec<Block>),
    /// An ordered or unordered list.
    List(List),
    /// A GFM pipe table.
    Table(Table),
    /// A thematic break (`---`, `***`, `___`).
    ThematicBreak,
    /// A raw HTML block (only emitted when raw HTML is allowed; otherwise the
    /// parser keeps it as a paragraph of escaped text).
    HtmlBlock(String),
    /// A GFM footnote definition `[^id]: content`. Kept in the block flow at
    /// source position; emitters skip it in normal flow and render a notes
    /// section from all definitions (numbered by first-reference order).
    FootnoteDefinition { id: String, blocks: Vec<Block> },
    /// A display mathematics block (`$$...$$` or ````math ... ````).
    MathBlock(String),
    /// A definition list (GFM-plus).
    DefinitionList(Vec<DefinitionItem>),
    /// A forced page/chapter break (book builder, bead j0o4). Renders as a
    /// zero-content boundary: a `break-after: page` div in HTML, a new page in
    /// PDF. Hosts insert it between merged chapters. The parser retains a
    /// source `<!-- pagebreak -->` as an HTML comment; the extended authoring
    /// profile promotes that standalone comment to a page break before export.
    PageBreak,
}

/// An item in a definition list: one or more terms, followed by one or more definitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionItem {
    /// The term(s) being defined.
    pub terms: Vec<Vec<Inline>>,
    /// The definition(s) for the term(s).
    pub definitions: Vec<Vec<Inline>>,
}

/// An ordered or unordered list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    /// True for ordered (`1.`) lists.
    pub ordered: bool,
    /// Starting number for ordered lists.
    pub start: u64,
    /// Tight lists render items without `<p>` wrappers / extra leading.
    pub tight: bool,
    /// The list items.
    pub items: Vec<ListItem>,
}

/// A single list item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// `Some(checked)` for GFM task-list items (`- [ ]` / `- [x]`).
    pub task: Option<bool>,
    /// The item's block content.
    pub blocks: Vec<Block>,
}

/// Column text alignment for a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// No explicit alignment.
    None,
    /// `:---`
    Left,
    /// `:--:`
    Center,
    /// `---:`
    Right,
    /// `---.`: align financial values at their decimal point. Enables explicit
    /// single/double footing rows in this table; ordinary GFM is unchanged.
    Decimal,
}

/// A horizontal merged cell in a table's physical column grid.
///
/// Row zero is the header; subsequent rows are indexed from one. The origin
/// cell owns its content, and the next `span - 1` cells must be empty. Entries
/// in [`Table::col_spans`] must be sorted by `(row, column)` and nonoverlapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableColumnSpan {
    pub row: usize,
    pub column: usize,
    pub span: usize,
}

/// A vertical merged cell in a table's physical row and column grid.
///
/// Row zero is the header; subsequent rows are indexed from one. A matching
/// [`TableColumnSpan`] at this origin supplies the rectangle's width. Every
/// covered slot except the origin must be empty. Entries in [`Table::row_spans`]
/// must be sorted by `(row, column)`; both span lists are validated together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableRowSpan {
    pub row: usize,
    pub column: usize,
    pub span: usize,
}

/// A table: a header row, per-column alignment, and body rows.
///
/// Ordinary GFM pipe tables have no spans. Safe HTML lowering preserves bounded
/// horizontal and vertical merged cells in this shared representation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    /// Per-column alignment. Missing entries use unspecified alignment.
    pub align: Vec<Align>,
    /// Header cells (one inline sequence per column).
    pub head: Vec<Vec<Inline>>,
    /// Body rows; each row is a list of cells.
    pub rows: Vec<Vec<Vec<Inline>>>,
    /// Sparse horizontal merged-cell geometry. Covered positions remain empty
    /// in the rectangular grid. Invalid metadata is ignored as a whole, so a
    /// caller cannot hide nonempty cells or make renderers index outside a row.
    pub col_spans: Vec<TableColumnSpan>,
    /// Sparse vertical merged-cell geometry. A matching horizontal span forms
    /// one rectangle; covered slots retain their empty physical source cells.
    pub row_spans: Vec<TableRowSpan>,
}

impl Table {
    /// Physical column count, including caller-provided ragged rows.
    #[must_use]
    pub fn column_count(&self) -> usize {
        self.align
            .len()
            .max(self.head.len())
            .max(self.rows.iter().map(Vec::len).max().unwrap_or(0))
    }

    /// Admit all merged-cell geometry once before laying out or emitting cells.
    ///
    /// `None` selects the ordinary rectangular representation for the complete
    /// table. Both lists are checked together for sorted origins, bounds,
    /// overlap, and empty covered cells. Validation retains only active spans,
    /// never another rectangular grid, and visits each covered source slot at
    /// most once. The ordinary horizontal-only path remains allocation-free.
    #[must_use]
    pub fn spans(&self) -> Option<TableSpans<'_>> {
        table_spans::validate(self)
    }

    /// Validated horizontal geometry; invalid vertical geometry also rejects it.
    #[must_use]
    pub fn column_spans(&self) -> Option<&[TableColumnSpan]> {
        self.spans().map(|spans| spans.columns)
    }

    /// Validated vertical geometry; invalid horizontal geometry also rejects it.
    #[must_use]
    pub fn row_spans(&self) -> Option<&[TableRowSpan]> {
        self.spans().map(|spans| spans.rows)
    }
}

/// An inline-level element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    /// Literal text.
    Text(String),
    /// `*em*` / `_em_`.
    Emphasis(Vec<Inline>),
    /// `**strong**` / `__strong__`.
    Strong(Vec<Inline>),
    /// `~~strikethrough~~` (GFM).
    Strikethrough(Vec<Inline>),
    /// `` `code span` ``.
    Code(String),
    /// `[text](dest "title")` link.
    Link {
        dest: String,
        title: Option<String>,
        content: Vec<Inline>,
    },
    /// `![alt](dest "title")` image.
    Image {
        dest: String,
        title: Option<String>,
        alt: String,
    },
    /// A soft line break (source newline within a paragraph).
    SoftBreak,
    /// A hard line break (two trailing spaces or a trailing backslash).
    HardBreak,
    /// Raw inline HTML (only when allowed).
    Html(String),
    /// A GFM footnote reference `[^id]`. The superscript number is assigned
    /// renderer-side by first-reference document order; `id` links the
    /// reference to its `[^id]:` definition. References whose id has no
    /// definition are rewritten to literal text by a post-parse pass.
    FootnoteRef { id: String },
    /// Inline mathematics (`$…$`).
    Math(String),
    /// Inline display mathematics (`$$…$$`).
    DisplayMath(String),
}

/// Try to interpret the blocks of a `BlockQuote` as a GitHub Flavored Markdown alert
/// (e.g. `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`).
/// Returns `Some((tag, label, body_blocks))` on match, or `None` if plain quote.
#[must_use]
pub fn alert_body(inner: &[Block]) -> Option<(&'static str, &'static str, Vec<Block>)> {
    let parts = alert_parts(inner)?;
    let mut body = Vec::new();
    if !parts.leading.is_empty() {
        body.push(Block::Paragraph(parts.leading.to_vec()));
    }
    body.extend_from_slice(parts.rest);
    Some((parts.tag, parts.label, body))
}

/// Borrow original child blocks so layout-owned source identities survive an
/// alert marker's removal. Only its optional leading paragraph needs rebuilding.
pub(crate) struct AlertParts<'a> {
    pub tag: &'static str,
    pub label: &'static str,
    pub leading: &'a [Inline],
    pub rest: &'a [Block],
}

pub(crate) fn alert_parts(inner: &[Block]) -> Option<AlertParts<'_>> {
    const TAGS: [(&str, &str); 5] = [
        ("note", "Note"),
        ("tip", "Tip"),
        ("important", "Important"),
        ("warning", "Warning"),
        ("caution", "Caution"),
    ];
    let first = inner.first()?;
    let Block::Paragraph(inlines) = first else {
        return None;
    };
    let Some(Inline::Text(text)) = inlines.first() else {
        return None;
    };
    let trimmed = text.trim_start_matches([' ', '\t']);
    let rest = trimmed.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let tag_raw = &rest[..close];
    let (tag, label) = TAGS.iter().find(|(t, _)| t.eq_ignore_ascii_case(tag_raw))?;

    // GFM: the first line is only the marker (optional trailing space/tab).
    // Same-line prose (`> [!NOTE] urgent`) stays a normal blockquote so the
    // text is not swallowed into a false callout.
    if !rest[close + 1..].bytes().all(|b| b == b' ' || b == b'\t') {
        return None;
    }
    if inlines.len() > 1 && !matches!(inlines[1], Inline::SoftBreak | Inline::HardBreak) {
        return None;
    }
    let rest_inlines = &inlines[1..];
    let start_idx = if matches!(
        rest_inlines.first(),
        Some(Inline::SoftBreak | Inline::HardBreak)
    ) {
        1
    } else {
        0
    };
    Some(AlertParts {
        tag,
        label,
        leading: &rest_inlines[start_idx..],
        rest: &inner[1..],
    })
}
