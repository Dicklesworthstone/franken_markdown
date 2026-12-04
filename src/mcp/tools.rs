//! MCP tool declarations and execution share the same argument contract.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{
    ERROR_INPUT_TOO_LARGE, ERROR_INVALID_OPTIONS, ERROR_RENDER_FAILED, INVALID_PARAMS, JsonValue,
    METHOD_NOT_FOUND, base64_encode,
};
use crate::layout::MicrotypeOptions;
use crate::{
    BaselineGrid, DarkModePolicy, FontEmbedding, FontFamily, FontScale, HtmlFontFormat,
    HtmlOptions, PdfAMode, PdfASettings, PdfOptions, Profile, SystemAppearance, Theme,
};

#[path = "resources.rs"]
pub(super) mod resources;

#[path = "file_options.rs"]
pub(super) mod file_options;

#[path = "source_render.rs"]
mod source_render;

#[path = "analysis.rs"]
mod analysis;

#[path = "book_tools.rs"]
mod book_tools;

#[path = "page.rs"]
mod page;

#[path = "running.rs"]
mod running;

pub(super) type ToolError = (i32, String, &'static str);
type Field = (&'static str, &'static str, &'static str);
type ToolSpec = (
    &'static str,
    &'static str,
    &'static [Field],
    &'static [&'static str],
);
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const AUTHORING_PROFILE: Field = (
    "profile",
    "string",
    "Markdown dialect ('commonmark-gfm' or 'gfm-plus'); omission preserves the default grammar",
);
const SMART_PUNCTUATION: Field = (
    "smartPunctuation",
    "boolean",
    "Curly quotes and apostrophes, -- as an en dash, --- as an em dash and ... as an ellipsis in static outputs; code, math, raw HTML prose, external URLs and image destinations are unchanged. Resolved local fragments track their original targets. Unavailable with interactiveHtml=true",
);
const APPEARANCE: Field = (
    "appearance",
    "string",
    "Publication palette: auto (default), light, dark, charcoal, high-contrast-light, or high-contrast-dark",
);

const HTML_FIELDS: &[Field] = &[
    AUTHORING_PROFILE,
    SMART_PUNCTUATION,
    APPEARANCE,
    (
        "images",
        "array",
        "Explicit image bytes keyed by Markdown destination; never fetched",
    ),
    (
        "fonts",
        "array",
        "Explicit TrueType bytes and optional weights for canonical font slots",
    ),
    ("markdown", "string", "Markdown source text to render"),
    ("font", "string", "Body font family ('sans' or 'serif')"),
    (
        "darkMode",
        "string",
        "Dark mode policy ('auto' or 'disabled')",
    ),
    (
        "customCss",
        "string",
        "Custom stylesheet CSS replacing default theme",
    ),
    ("title", "string", "Document title metadata"),
    ("lang", "string", "Document language tag (e.g. 'en', 'de')"),
    (
        "allowRawHtml",
        "boolean",
        "Pass raw HTML through without escaping",
    ),
    ("toc", "boolean", "Generate a table of contents"),
    (
        "tocDepth",
        "integer",
        "Maximum table-of-contents heading depth (1..6)",
    ),
    (
        "htmlFontFormat",
        "string",
        "Font format ('woff1', 'woff2', or 'ttf')",
    ),
    (
        "fontEmbedding",
        "string",
        "HTML/EPUB font policy ('subset' by default, or 'full' to retain all OpenType shaping tables)",
    ),
    (
        "interactiveHtml",
        "boolean",
        "Generate lightweight self-hosting interactive HTML that retains the selected authoring profile after edits and save/reopen; cannot be combined with smartPunctuation=true",
    ),
    (
        "fontScale",
        "string",
        "Typographic scale preset or multiplier ('sm', '125%')",
    ),
];
const PDF_FIELDS: &[Field] = &[
    AUTHORING_PROFILE,
    SMART_PUNCTUATION,
    APPEARANCE,
    (
        "page",
        "object",
        "PDF paper, orientation and margins in points",
    ),
    (
        "baseFontSize",
        "number",
        "Base PDF text size in points (6..24)",
    ),
    ("headingScale", "number", "Per-step heading ratio (1.05..2)"),
    (
        "h1Scale",
        "number",
        "H1 size as a multiple of the body size (1..4)",
    ),
    (
        "tableFontSize",
        "number",
        "Nominal table size in points (5..24), capped by the renderer to the body size",
    ),
    (
        "themeSpacing",
        "boolean",
        "Use shared theme leading and table padding for PDF layout; numeric spacing values imply true and cannot be combined with false",
    ),
    (
        "lineHeight",
        "number",
        "PDF body and table leading as a font-size multiplier (1..4); enables themeSpacing",
    ),
    (
        "tableCellPaddingXEm",
        "number",
        "PDF table padding on each horizontal side in em (0..8); enables themeSpacing",
    ),
    (
        "tableCellPaddingYEm",
        "number",
        "PDF table padding above and below each logical row in em (0..8); enables themeSpacing",
    ),
    (
        "images",
        "array",
        "Explicit image bytes keyed by Markdown destination; never fetched",
    ),
    (
        "fonts",
        "array",
        "Explicit TrueType bytes and optional weights for canonical font slots",
    ),
    ("markdown", "string", "Markdown source text to render"),
    ("font", "string", "Body font family ('sans' or 'serif')"),
    ("title", "string", "Document title metadata"),
    ("author", "string", "Document author metadata"),
    ("lang", "string", "Document language tag for hyphenation"),
    (
        "fontScale",
        "string",
        "Typographic scale preset or multiplier",
    ),
    ("fitToPages", "integer", "Positive adaptive page budget"),
    (
        "microtype",
        "string",
        "Microtypography ('off', 'protrusion', 'full', 'all', 'protrusion-only', 'expansion'); protrusion and full also allow 1.5% glyph expansion",
    ),
    (
        "microtypeExpansion",
        "integer",
        "Glyph-expansion budget in per mille of the line width (0-50); 0 turns expansion off",
    ),
    (
        "typographyHomogeneous",
        "boolean",
        "Gradual adjacent demerits in the line breaker",
    ),
    (
        "typographyAntiriver",
        "boolean",
        "Penalize white rivers through justified paragraphs",
    ),
    (
        "raggedRight",
        "boolean",
        "Set body paragraphs flush left with a ragged right edge instead of justified",
    ),
    (
        "typographyPareto",
        "boolean",
        "Pareto-front line breaking safety net",
    ),
    (
        "optimalPagination",
        "boolean",
        "Globally optimal (Plass) PDF page breaking",
    ),
    (
        "footnoteBacklinks",
        "boolean",
        "Link PDF note numbers back to their first citation (default false)",
    ),
    (
        "splitFootnotes",
        "boolean",
        "Continue long notes across page feet; supports optimal/strict pagination and baseline grids (default false)",
    ),
    (
        "strictPagination",
        "boolean",
        "Require exact final page breaking; implies optimalPagination and refuses planner fallback",
    ),
    (
        "baselineGridPt",
        "number",
        "PDF body baseline spacing in points (1..144, rounded to 0.001); 0 disables it; incompatible with fitToPages",
    ),
    (
        "codeLineNumbers",
        "boolean",
        "Render line numbers in code blocks",
    ),
    (
        "pageNumbers",
        "boolean",
        "Render running page numbers in the bottom margin",
    ),
    (
        "running",
        "object",
        "Running header/footer text slots with {page} {pages} {title} {author} {date} tokens",
    ),
    ("toc", "boolean", "Generate a table of contents"),
    (
        "tocDepth",
        "integer",
        "Maximum table-of-contents heading depth (1..6)",
    ),
    ("pdfA", "string", "PDF/A profile ('2b' or 'off')"),
    (
        "pdfAStrict",
        "boolean",
        "Fail closed on non-conformable PDF/A; requires pdfA='2b'",
    ),
    (
        "metadataEpochSeconds",
        "integer",
        "Deterministic nonnegative UNIX epoch timestamp",
    ),
];
const VERIFY_FIELDS: &[Field] = &[
    ("markdown", "string", "Markdown source text to verify"),
    (
        "a11y",
        "boolean",
        "Restrict findings to the accessibility audit",
    ),
];
const FILE_FIELDS: &[Field] = &[
    (
        "expandIncludes",
        "boolean",
        "Expand bounded local Markdown includes inside the input file's directory (default false); image and font files are never loaded implicitly",
    ),
    (
        "images",
        "array",
        "Explicit image bytes keyed by Markdown destination; never fetched",
    ),
    (
        "fonts",
        "array",
        "Explicit TrueType bytes and optional weights for canonical font slots",
    ),
    (
        "path",
        "string",
        "Local path to a UTF-8 Markdown regular file",
    ),
    (
        "to",
        "string",
        "Output format ('html', 'pdf', 'both', 'epub', 'svg')",
    ),
    (
        "out",
        "string",
        "Optional output path; 'both' replaces its extension with .html and .pdf",
    ),
];
const TOOLS: &[ToolSpec] = &[
    (
        "fmd.stats",
        "Analyze caller-supplied Markdown for word counts, readability, structure, heading outline and link findings. Returns the shared document-statistics JSON; no rendering, includes, file or network access.",
        analysis::STATS_FIELDS,
        &["markdown"],
    ),
    (
        "fmd.diff",
        "Compare two caller-supplied Markdown revisions. Returns typed semantic changes with old/new block indices by default, or a self-contained HTML review with format='html'. Both revisions share one authoring profile and one combined source-byte budget; no file or network access.",
        analysis::DIFF_FIELDS,
        &["oldMarkdown", "newMarkdown"],
    ),
    (
        "fmd.verify_book",
        "Check chapter, heading and footnote navigation in explicitly supplied chapters/include sources. Default target=navigation returns the existing source report; target=pdf audits the actual assembled PDF with publication options, explicit resources, final positioned text and destinations. Findings are report data, not PDF/A or PDF/UA certification. No file or network access.",
        book_tools::SOURCE_FIELDS,
        &["chapters"],
    ),
    (
        "fmd.render_book",
        "Publish explicitly supplied chapters and include sources as a PDF book, EPUB, or HTML-site ZIP. to=all parses once and returns all three. Artifact data is base64 inside a JSON receipt; PDF fidelity diagnostics accompany its output and the response in warnings. No file or network access.",
        book_tools::SOURCE_FIELDS,
        &["chapters"],
    ),
    (
        "fmd.render_html",
        "Render Markdown to self-contained HTML with inlined fonts and styles. Recoverable parser diagnostics accompany the HTML in warnings with source byte ranges.",
        HTML_FIELDS,
        &["markdown"],
    ),
    (
        "fmd.render_pdf",
        "Render Markdown to deterministic PDF with embedded subsets, returned as base64. Recoverable parser, fidelity and pagination diagnostics accompany the PDF in warnings.",
        PDF_FIELDS,
        &["markdown"],
    ),
    (
        "fmd.render_svg",
        "Render caller-supplied Markdown to a standalone SVG poster. Explicit image/font bytes are optional; recoverable parser and rendering diagnostics accompany the SVG text in warnings. No file or network access.",
        &[],
        &["markdown"],
    ),
    (
        "fmd.render_epub",
        "Render caller-supplied Markdown to a deterministic EPUB, returned as base64. Recoverable parser diagnostics accompany the archive in warnings. Optional images/fonts are supplied as explicit bytes; no file or network access.",
        &[],
        &["markdown"],
    ),
    (
        "fmd.verify",
        "Audit configured PDF layout, text, anchors, accessibility, and overflow, including strict pagination admission; not a PDF/A conformance validator.",
        VERIFY_FIELDS,
        &["markdown"],
    ),
    (
        "fmd.capabilities",
        "Discover the stable feature contract and theme model.",
        &[],
        &[],
    ),
    (
        "fmd.render_file",
        "Render a local Markdown file, optionally expanding local includes with expandIncludes. HTML/SVG return text; PDF/EPUB return base64. Without out, both returns a JSON outputs array with format, mimeType, encoding and data. With out, all artifacts are rendered and staged before replacement; the source and all included files are protected. Parser diagnostics accompany successful output in warnings; expanded inputs explicitly label their expanded-source byte ranges.",
        FILE_FIELDS,
        &["path"],
    ),
];

fn integer_bounds(name: &str) -> (u64, u64) {
    match name {
        "tocDepth" => (1, 6),
        "maxOutputBytes" => (1, book_tools::MAX_OUTPUT_BYTES),
        "maxReportBytes" => (1, book_tools::MAX_REPORT_BYTES),
        "fitToPages" => (1, MAX_SAFE_INTEGER.min(usize::MAX as u64)),
        _ => (0, MAX_SAFE_INTEGER),
    }
}

fn number_bounds(name: &str) -> Option<(f64, f64)> {
    match name {
        "maxWidthPt" => Some((144.0, 14400.0)),
        "baseFontSize" => Some((6.0, 24.0)),
        "headingScale" => Some((1.05, 2.0)),
        "h1Scale" => Some((1.0, 4.0)),
        "tableFontSize" => Some((5.0, 24.0)),
        "lineHeight" => Some((1.0, 4.0)),
        "tableCellPaddingXEm" | "tableCellPaddingYEm" => Some((0.0, 8.0)),
        "baselineGridPt" => Some((0.0, 144.0)),
        _ => None,
    }
}

fn fields_for(name: &str, base: &[Field]) -> Vec<Field> {
    if name == "fmd.render_svg" {
        return file_options::source_fields("svg");
    }
    if name == "fmd.render_epub" {
        return file_options::source_fields("epub");
    }
    if name == "fmd.render_book" {
        return book_tools::fields();
    }
    if name == "fmd.verify_book" {
        return book_tools::verification_fields();
    }
    if name == "fmd.render_file" {
        return file_options::fields();
    }
    if name != "fmd.verify" {
        return base.to_vec();
    }
    // Verification uses the production page planner, baseline grid and explicit
    // byte resources, so strict pagination applies to the audited layout too.
    // PDF/A is serialization/conformance, not a claim the verifier can make.
    let mut fields = BTreeMap::new();
    for &field in base.iter().chain(PDF_FIELDS) {
        if !matches!(field.0, "pdfA" | "pdfAStrict") {
            fields.entry(field.0).or_insert(field);
        }
    }
    fields.into_values().collect()
}

pub fn tools_list_result() -> JsonValue {
    let tools = TOOLS
        .iter()
        .map(|(name, description, fields, required)| {
            let fields = fields_for(name, fields);
            let file_tool = *name == "fmd.render_file";
            let book_tool = matches!(*name, "fmd.render_book" | "fmd.verify_book");
            let properties = fields
                .iter()
                .map(|(name, kind, description)| {
                    if book_tool && let Some(schema) = book_tools::schema(name) {
                        return ((*name).to_owned(), schema);
                    }
                    if matches!(*name, "images" | "fonts") {
                        return ((*name).to_owned(), resources::schema(name));
                    }
                    if *name == "page" {
                        return ((*name).to_owned(), page::schema());
                    }
                    if *name == "running" {
                        return ((*name).to_owned(), running::schema());
                    }
                    let mut property = BTreeMap::from([
                        ("type".to_string(), JsonValue::String((*kind).to_string())),
                        (
                            "description".to_string(),
                            JsonValue::String((*description).to_string()),
                        ),
                    ]);
                    if file_tool {
                        property.insert(
                            "description".to_string(),
                            JsonValue::String(format!(
                                "{description}. Supported targets: {}",
                                file_options::supported_targets(name),
                            )),
                        );
                    }
                    if let Some((min, max)) = number_bounds(name) {
                        property.insert("minimum".to_string(), JsonValue::Number(min));
                        property.insert("maximum".to_string(), JsonValue::Number(max));
                    }
                    if *name == "baselineGridPt" {
                        property.insert(
                            "anyOf".to_string(),
                            JsonValue::Array(vec![
                                JsonValue::Object(BTreeMap::from([(
                                    "const".to_string(),
                                    JsonValue::Number(0.0),
                                )])),
                                JsonValue::Object(BTreeMap::from([(
                                    "minimum".to_string(),
                                    JsonValue::Number(1.0),
                                )])),
                            ]),
                        );
                    }
                    if *kind == "integer" {
                        let (min, max) = integer_bounds(name);
                        property.insert("minimum".to_string(), JsonValue::Number(min as f64));
                        property.insert("maximum".to_string(), JsonValue::Number(max as f64));
                    }
                    if *name == "profile" {
                        property.insert(
                            "enum".to_string(),
                            JsonValue::Array(
                                ["commonmark-gfm", "gfm-plus"]
                                    .into_iter()
                                    .map(|value| JsonValue::String(value.to_string()))
                                    .collect(),
                            ),
                        );
                    }
                    if *name == "appearance" {
                        property.insert(
                            "enum".to_string(),
                            JsonValue::Array(
                                [
                                    SystemAppearance::Auto,
                                    SystemAppearance::Light,
                                    SystemAppearance::Dark,
                                    SystemAppearance::Charcoal,
                                    SystemAppearance::HighContrastLight,
                                    SystemAppearance::HighContrastDark,
                                ]
                                .into_iter()
                                .map(|value| JsonValue::String(value.as_str().to_string()))
                                .collect(),
                            ),
                        );
                    }
                    if *name == "format" {
                        property.insert(
                            "enum".to_string(),
                            JsonValue::Array(
                                ["json", "html"]
                                    .into_iter()
                                    .map(|value| JsonValue::String(value.to_string()))
                                    .collect(),
                            ),
                        );
                    }
                    ((*name).to_string(), JsonValue::Object(property))
                })
                .collect();
            let mut schema = BTreeMap::from([
                ("type".to_string(), JsonValue::String("object".to_string())),
                ("properties".to_string(), JsonValue::Object(properties)),
                ("additionalProperties".to_string(), JsonValue::Bool(false)),
            ]);
            if !required.is_empty() {
                schema.insert(
                    "required".to_string(),
                    JsonValue::Array(
                        required
                            .iter()
                            .map(|name| JsonValue::String((*name).to_string()))
                            .collect(),
                    ),
                );
            }
            if *name == "fmd.verify_book" {
                schema.insert(
                    "allOf".to_string(),
                    JsonValue::Array(vec![book_tools::verification_admission_schema()]),
                );
            }
            JsonValue::Object(BTreeMap::from([
                ("name".to_string(), JsonValue::String((*name).to_string())),
                (
                    "description".to_string(),
                    JsonValue::String((*description).to_string()),
                ),
                ("inputSchema".to_string(), JsonValue::Object(schema)),
            ]))
        })
        .collect();
    JsonValue::Object(BTreeMap::from([(
        "tools".to_string(),
        JsonValue::Array(tools),
    )]))
}

fn invalid_options(message: impl Into<String>, reason: &'static str) -> ToolError {
    (ERROR_INVALID_OPTIONS, message.into(), reason)
}

/// Preserve actionable pagination failures across every MCP rendering route.
pub(super) fn engine_failure(
    error: crate::RenderError,
    context: impl std::fmt::Display,
    fallback_reason: &'static str,
) -> ToolError {
    let reason = if matches!(&error, crate::RenderError::Pagination(_)) {
        error.code()
    } else {
        fallback_reason
    };
    (ERROR_RENDER_FAILED, format!("{context}: {error}"), reason)
}

fn validate_arguments(
    args: &JsonValue,
    fields: &[Field],
    required: &[&str],
) -> Result<(), ToolError> {
    let args = args.as_object().ok_or_else(|| {
        (
            INVALID_PARAMS,
            "Tool arguments must be an object".to_string(),
            "invalid_params",
        )
    })?;
    for (name, value) in args {
        let (_, kind, _) = fields
            .iter()
            .find(|(key, _, _)| *key == name.as_str())
            .ok_or_else(|| {
                (
                    INVALID_PARAMS,
                    format!("Unknown tool argument: '{name}'"),
                    "invalid_params",
                )
            })?;
        let valid = match *kind {
            "string" => matches!(value, JsonValue::String(_)),
            "boolean" => matches!(value, JsonValue::Bool(_)),
            "array" => matches!(value, JsonValue::Array(_)),
            "object" => matches!(value, JsonValue::Object(_)),
            "number" => value.as_f64().is_some_and(|number| {
                number.is_finite()
                    && number_bounds(name).is_none_or(|(min, max)| (min..=max).contains(&number))
            }),
            "integer" => {
                let (min, max) = integer_bounds(name);
                value
                    .as_u64()
                    .is_some_and(|value| (min..=max).contains(&value))
            }
            _ => false,
        };
        if !valid {
            return Err((
                INVALID_PARAMS,
                format!("Invalid '{name}': expected {kind} in the advertised range"),
                "invalid_params",
            ));
        }
    }
    for name in required {
        if !args.contains_key(*name) {
            let reason = match *name {
                "markdown" => "missing_markdown",
                "oldMarkdown" => "missing_old_markdown",
                "newMarkdown" => "missing_new_markdown",
                "chapters" => "missing_chapters",
                _ => "missing_path",
            };
            return Err(invalid_options(
                format!("Missing required argument: '{name}'"),
                reason,
            ));
        }
    }
    Ok(())
}

fn string<'a>(args: &'a JsonValue, name: &str) -> Option<&'a str> {
    args.get(name).and_then(JsonValue::as_str)
}

fn boolean(args: &JsonValue, name: &str) -> bool {
    args.get(name).and_then(JsonValue::as_bool).unwrap_or(false)
}

/// Source grammar must be selected before parsing, include expansion, or I/O.
/// Applying an output profile to an already parsed default AST cannot recover
/// inline delimiters split by extension-specific block parsing.
fn authoring_profile(args: &JsonValue) -> Result<Option<Profile>, ToolError> {
    match string(args, "profile") {
        None => Ok(None),
        Some("commonmark-gfm") => Ok(Some(Profile::CommonMarkGfm)),
        Some("gfm-plus") => Ok(Some(Profile::GfmPlus)),
        Some(_) => Err(invalid_options(
            "profile must be 'commonmark-gfm' or 'gfm-plus'",
            "invalid_profile",
        )),
    }
}

fn appearance(args: &JsonValue) -> Result<SystemAppearance, ToolError> {
    string(args, "appearance")
        .map(|value| {
            value.parse().map_err(|message: &str| {
                invalid_options(
                    format!("Invalid appearance '{value}': {message}"),
                    "invalid_appearance",
                )
            })
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

fn theme(args: &JsonValue) -> Result<Theme, ToolError> {
    let mut theme = Theme::for_appearance(appearance(args)?);
    if let Some(font) = string(args, "font") {
        theme.font = FontFamily::parse(font)
            .ok_or_else(|| invalid_options(format!("Invalid font '{font}'"), "invalid_font"))?;
    }
    if let Some(scale) = string(args, "fontScale") {
        let scale = FontScale::parse(scale).ok_or_else(|| {
            invalid_options(format!("Invalid fontScale '{scale}'"), "invalid_font_scale")
        })?;
        theme = theme.with_font_scale(scale);
    }
    Ok(theme)
}

fn toc_depth(args: &JsonValue) -> Result<Option<u8>, ToolError> {
    args.get("tocDepth")
        .map(|value| {
            value
                .as_u64()
                .filter(|depth| (1..=6).contains(depth))
                .and_then(|depth| u8::try_from(depth).ok())
                .ok_or_else(|| {
                    invalid_options(
                        "tocDepth must be an integer from 1 to 6",
                        "invalid_toc_depth",
                    )
                })
        })
        .transpose()
}

fn html_options(args: &JsonValue) -> Result<HtmlOptions, ToolError> {
    let mut theme = theme(args)?;
    if let Some(policy) = string(args, "darkMode") {
        theme.dark_mode = match policy.trim().to_ascii_lowercase().as_str() {
            "auto" => DarkModePolicy::Auto,
            "disabled" => DarkModePolicy::Disabled,
            _ => {
                return Err(invalid_options(
                    "darkMode must be 'auto' or 'disabled'",
                    "invalid_dark_mode",
                ));
            }
        };
    }
    let html_font_format = string(args, "htmlFontFormat")
        .map(|format| {
            HtmlFontFormat::parse(format).ok_or_else(|| {
                invalid_options(
                    "htmlFontFormat must be 'woff1', 'woff2', or 'ttf'",
                    "invalid_html_font_format",
                )
            })
        })
        .transpose()?
        .unwrap_or_default();
    let font_embedding = string(args, "fontEmbedding")
        .map(|policy| {
            FontEmbedding::parse(policy).ok_or_else(|| {
                invalid_options(
                    "fontEmbedding must be 'subset' or 'full'",
                    "invalid_font_embedding",
                )
            })
        })
        .transpose()?
        .unwrap_or_default();
    Ok(HtmlOptions {
        theme,
        profile: authoring_profile(args)?,
        title: string(args, "title").map(str::to_string),
        custom_css: string(args, "customCss").map(str::to_string),
        lang: string(args, "lang").map(str::to_string),
        allow_raw_html: boolean(args, "allowRawHtml"),
        toc: boolean(args, "toc"),
        toc_depth: toc_depth(args)?,
        html_font_format,
        font_embedding,
        ..Default::default()
    })
}

/// EPUB consumes creator metadata in addition to the shared HTML settings.
/// Keep the existing HTML/paired-export policy, where author is PDF-only.
fn epub_options(args: &JsonValue) -> Result<HtmlOptions, ToolError> {
    let mut options = html_options(args)?;
    options.author = string(args, "author").map(str::to_string);
    Ok(options)
}

/// Match the explicit-spacing contract used by native and browser rendering.
/// Keep these PDF-only values out of the shared HTML theme in paired exports.
fn pdf_theme_spacing(args: &JsonValue, theme: &mut Theme) -> Result<bool, ToolError> {
    let explicit = ["lineHeight", "tableCellPaddingXEm", "tableCellPaddingYEm"]
        .iter()
        .any(|name| args.get(name).is_some());
    let enabled = args.get("themeSpacing").and_then(JsonValue::as_bool);
    if explicit && enabled == Some(false) {
        return Err(invalid_options(
            "Numeric PDF spacing requires themeSpacing; omit themeSpacing or set it to true",
            "invalid_theme_spacing",
        ));
    }
    if let Some(value) = args.get("lineHeight").and_then(JsonValue::as_f64) {
        theme.spacing.line_height = value as f32;
    }
    if let Some(value) = args.get("tableCellPaddingXEm").and_then(JsonValue::as_f64) {
        theme.spacing.table_cell_padding_x_em = value as f32;
    }
    if let Some(value) = args.get("tableCellPaddingYEm").and_then(JsonValue::as_f64) {
        theme.spacing.table_cell_padding_y_em = value as f32;
    }
    Ok(enabled.unwrap_or(explicit))
}

fn pdf_options(args: &JsonValue) -> Result<(PdfOptions, PdfASettings), ToolError> {
    let microtype = match MicrotypeOptions::from_mode_name(
        string(args, "microtype").unwrap_or("off"),
    ) {
        Some(microtype) => microtype,
        None => {
            return Err(invalid_options(
                "microtype must be 'off', 'protrusion', 'full', 'all', 'protrusion-only' or 'expansion'",
                "invalid_microtype",
            ));
        }
    };
    let microtype = match args.get("microtypeExpansion") {
        None => microtype,
        Some(value) => value
            .as_u64()
            .and_then(|budget| u16::try_from(budget).ok())
            .filter(|budget| *budget <= MicrotypeOptions::MAX_EXPANSION_PER_MILLE)
            .map(|budget| microtype.with_expansion_per_mille(budget))
            .ok_or_else(|| {
                invalid_options(
                    "microtypeExpansion must be a per-mille budget from 0 to 50",
                    "invalid_microtype_expansion",
                )
            })?,
    };
    let fit_to_pages = args
        .get("fitToPages")
        .map(|value| {
            value
                .as_u64()
                .filter(|pages| *pages > 0)
                .and_then(|pages| usize::try_from(pages).ok())
                .ok_or_else(|| {
                    invalid_options(
                        "fitToPages must be a positive supported page count",
                        "invalid_fit_to_pages",
                    )
                })
        })
        .transpose()?;
    let mode = string(args, "pdfA")
        .map(|mode| {
            PdfAMode::parse(mode)
                .ok_or_else(|| invalid_options("pdfA must be '2b' or 'off'", "invalid_pdf_a"))
        })
        .transpose()?
        .unwrap_or_default();
    let strict = boolean(args, "pdfAStrict");
    if strict && mode == PdfAMode::Off {
        return Err(invalid_options(
            "pdfAStrict requires pdfA='2b'",
            "invalid_pdf_a",
        ));
    }
    let mut theme = theme(args)?;
    let use_theme_spacing = pdf_theme_spacing(args, &mut theme)?;
    if let Some(page) = page::parse(args.get("page"))? {
        theme.page = page;
    }
    let baseline_grid = match args.get("baselineGridPt").and_then(JsonValue::as_f64) {
        None | Some(0.0) => None,
        Some(points) => Some(
            BaselineGrid::from_points(points)
                .map_err(|error| invalid_options(error.to_string(), "invalid_baseline_grid"))?,
        ),
    };
    if baseline_grid.is_some() && fit_to_pages.is_some() {
        return Err(invalid_options(
            "baselineGridPt cannot be combined with fitToPages; set baselineGridPt to 0 or omit fitToPages",
            "baseline_grid_incompatible",
        ));
    }
    theme.page.baseline_grid = baseline_grid;
    let strict_pagination = boolean(args, "strictPagination");
    Ok((
        PdfOptions {
            theme,
            use_theme_spacing,
            profile: authoring_profile(args)?,
            base_font_size: args
                .get("baseFontSize")
                .and_then(JsonValue::as_f64)
                .map(|n| n as f32),
            heading_scale: args
                .get("headingScale")
                .and_then(JsonValue::as_f64)
                .map(|n| n as f32),
            h1_scale: args
                .get("h1Scale")
                .and_then(JsonValue::as_f64)
                .map(|n| n as f32),
            table_font_size: args
                .get("tableFontSize")
                .and_then(JsonValue::as_f64)
                .map(|n| n as f32),
            title: string(args, "title").map(str::to_string),
            author: string(args, "author").map(str::to_string),
            lang: string(args, "lang").map(str::to_string),
            fit_to_pages,
            gradual_demerits: boolean(args, "typographyHomogeneous"),
            river_penalty: boolean(args, "typographyAntiriver"),
            ragged_right: boolean(args, "raggedRight"),
            pareto_line_breaking: boolean(args, "typographyPareto"),
            optimal_pagination: boolean(args, "optimalPagination") || strict_pagination,
            strict_pagination,
            footnote_backlinks: boolean(args, "footnoteBacklinks"),
            split_footnotes: boolean(args, "splitFootnotes"),
            code_line_numbers: boolean(args, "codeLineNumbers"),
            page_numbers: boolean(args, "pageNumbers"),
            running: running::parse(args.get("running"))?,
            toc: boolean(args, "toc"),
            toc_depth: toc_depth(args)?,
            metadata_epoch_seconds: args.get("metadataEpochSeconds").and_then(JsonValue::as_u64),
            microtype,
            ..Default::default()
        },
        PdfASettings { mode, strict },
    ))
}

fn markdown(args: &JsonValue, limit: u64) -> Result<&str, ToolError> {
    let markdown = string(args, "markdown").ok_or_else(|| {
        invalid_options("Missing required argument: 'markdown'", "missing_markdown")
    })?;
    if markdown.len() as u64 > limit {
        return Err((
            ERROR_INPUT_TOO_LARGE,
            format!(
                "Markdown input length {} exceeds limit {limit}",
                markdown.len()
            ),
            "input_too_large",
        ));
    }
    Ok(markdown)
}

pub fn handle_tool_call(
    params: Option<&JsonValue>,
    max_input_bytes: u64,
) -> Result<JsonValue, ToolError> {
    let params = params.and_then(JsonValue::as_object).ok_or_else(|| {
        (
            INVALID_PARAMS,
            "Expected params object with name and arguments".to_string(),
            "invalid_params",
        )
    })?;
    let name = params
        .get("name")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| {
            (
                INVALID_PARAMS,
                "Missing tool name string".to_string(),
                "invalid_params",
            )
        })?;
    let (_, _, fields, required) = TOOLS
        .iter()
        .find(|(tool, _, _, _)| *tool == name)
        .ok_or_else(|| {
            (
                METHOD_NOT_FOUND,
                format!("Unknown tool: '{name}'"),
                "method_not_found",
            )
        })?;
    let default_args = JsonValue::Object(BTreeMap::new());
    let args = params.get("arguments").unwrap_or(&default_args);
    let fields = fields_for(name, fields);
    validate_arguments(args, &fields, required)?;
    if name == "fmd.verify_book" {
        // Reject PDF-only fields in default navigation mode before parsing any
        // rendering option, preserving the existing source-only error contract.
        book_tools::verification_target(args)?;
    }
    // Validate the dialect before source or resource admission. Interactive
    // HTML retains it in an owned manifest for subsequent offline edits.
    let _ = authoring_profile(args)?;
    interactive_without_smart_punctuation(args)?;
    // A palette must be admitted before source reads or resource decoding,
    // including file and multi-format book publication.
    let _ = appearance(args)?;
    let started = Instant::now();
    let result = execute(name, args, max_input_bytes);
    eprintln!("fmd mcp tool '{name}' completed in {:?}", started.elapsed());
    result
}

/// Interactive HTML re-renders edits in the page without smart punctuation,
/// so the two cannot be combined.
fn interactive_without_smart_punctuation(args: &JsonValue) -> Result<(), ToolError> {
    if boolean(args, "interactiveHtml") && boolean(args, "smartPunctuation") {
        return Err(invalid_options(
            "smartPunctuation=true cannot be retained after editing interactiveHtml; set interactiveHtml=false for static HTML, or smartPunctuation=false for an editable workspace",
            "smart_punctuation_incompatible",
        ));
    }
    Ok(())
}

/// Parse once for publication while retaining the source-owned diagnostics.
/// `smartPunctuation` applies typographic punctuation right after parsing,
/// so every format renders, and verification measures, the same text.
pub(super) fn parse_render_source(
    source: &str,
    profile: Option<Profile>,
    args: &JsonValue,
) -> (crate::ast::Document, Vec<crate::ParseDiagnostic>) {
    let mut parsed = crate::parse_markdown_spanned_with_profile(source, profile);
    let diagnostics = std::mem::take(&mut parsed.diagnostics);
    let mut document = parsed.into_document();
    if boolean(args, "smartPunctuation") {
        crate::smarten_punctuation(&mut document);
    }
    (document, diagnostics)
}

fn execute(name: &str, args: &JsonValue, limit: u64) -> Result<JsonValue, ToolError> {
    let render_error =
        |error: crate::RenderError| engine_failure(error, "Render failed", "render_failed");
    match name {
        "fmd.stats" => analysis::stats(args, limit),
        "fmd.diff" => analysis::diff(args, limit),
        "fmd.render_html" => {
            let source = markdown(args, limit)?;
            let mut options = html_options(args)?;
            let assets = resources::parse(args)?;
            options.font_assets = assets.fonts;
            options.image_assets = assets.images;
            let (doc, diagnostics) = parse_render_source(source, options.profile, args);
            let html = if boolean(args, "interactiveHtml") {
                crate::interactive::render_interactive_html_checked(&doc, source, &options)
                    .map_err(render_error)?
            } else {
                crate::render_html_document(&doc, &options).map_err(render_error)?
            };
            Ok(resources::with_parser_warnings(
                wrap_text_content(&html),
                &diagnostics,
                false,
            ))
        }
        "fmd.render_pdf" => {
            let source = markdown(args, limit)?;
            let (mut options, settings) = pdf_options(args)?;
            let assets = resources::parse(args)?;
            options.font_assets = assets.fonts;
            options.image_assets = assets.images;
            let (doc, diagnostics) = parse_render_source(source, options.profile, args);
            let rendered = crate::render_pdf_document_with_diagnostics(
                &doc,
                &options,
                settings,
                crate::PdfEmitOptions::default(),
            )
            .map_err(render_error)?;
            Ok(resources::with_parser_warnings(
                resources::with_pdf_warnings(
                    wrap_text_content(&base64_encode(&rendered.bytes)),
                    &rendered.warnings,
                ),
                &diagnostics,
                false,
            ))
        }
        "fmd.verify" => {
            let source = markdown(args, limit)?;
            let (mut options, _) = pdf_options(args)?;
            let assets = resources::parse(args)?;
            options.font_assets = assets.fonts;
            options.image_assets = assets.images;
            // Verification must expose bounded parser degradation as well as
            // layout findings. Keep original UTF-8 source offsets and select
            // the grammar before parsing, as native and browser audits do.
            let parsed = crate::parse_markdown_spanned_with_profile(source, options.profile);
            let parse_findings = parsed
                .diagnostics
                .iter()
                .map(|diagnostic| crate::verify::VerifyFinding {
                    code: diagnostic.code,
                    detail: format!(
                        "{} (source bytes {}..{})",
                        diagnostic.message, diagnostic.span.start, diagnostic.span.end,
                    ),
                })
                .collect();
            let mut document = parsed.into_document();
            if boolean(args, "smartPunctuation") {
                crate::smarten_punctuation(&mut document);
            }
            let report = crate::verify::verify_pdf_result(&document, &options)
                .map_err(|error| engine_failure(error, "Verification failed", "verify_failed"))?;
            let report = crate::verify::with_extra_findings(report, parse_findings);
            let report = if boolean(args, "a11y") {
                crate::verify::filter_a11y(report)
            } else {
                report
            };
            Ok(wrap_text_content(&crate::verify::to_json(&report)))
        }
        "fmd.capabilities" => {
            let json = format!(
                "{{\"tool\":\"fmd\",\"version\":\"{}\",\"contract_version\":\"0.1.0\",\"outputs\":[\"html\",\"pdf\",\"both\",\"epub\",\"svg\"],\"theme_model\":{{\"status\":\"structured_v1\",\"default\":{}}},\"features\":{{\"html\":\"available\",\"pdf\":\"available_v0_embedded_subset_fonts\",\"mcp\":\"available_stdio_jsonrpc\",\"mcp_resources\":\"available_explicit_base64_bytes\",\"mcp_book\":\"available_explicit_sources\"}}}}",
                env!("CARGO_PKG_VERSION"),
                Theme::default().to_config_json()
            );
            Ok(wrap_text_content(&json))
        }
        "fmd.render_file" => super::file_render::render_file(args, limit),
        "fmd.render_svg" => source_render::render_svg(args, limit),
        "fmd.render_epub" => source_render::render_epub(args, limit),
        "fmd.render_book" => book_tools::render(args, limit),
        "fmd.verify_book" => book_tools::verify(args, limit),
        _ => Err((
            METHOD_NOT_FOUND,
            format!("Unknown tool: '{name}'"),
            "method_not_found",
        )),
    }
}

pub(super) fn wrap_text_content(text: &str) -> JsonValue {
    let content = JsonValue::Object(BTreeMap::from([
        ("type".to_string(), JsonValue::String("text".to_string())),
        ("text".to_string(), JsonValue::String(text.to_string())),
    ]));
    JsonValue::Object(BTreeMap::from([
        ("content".to_string(), JsonValue::Array(vec![content])),
        ("isError".to_string(), JsonValue::Bool(false)),
    ]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::mcp::parse_json;

    #[test]
    fn html_options_apply_previously_ignored_fields() {
        let args = parse_json(r#"{"darkMode":"disabled","toc":true,"tocDepth":2,"htmlFontFormat":"woff2","font":"serif"}"#).unwrap();
        let opts = html_options(&args).unwrap();
        assert_eq!(opts.theme.dark_mode, DarkModePolicy::Disabled);
        assert_eq!(opts.theme.font, FontFamily::Serif);
        assert_eq!(opts.toc_depth, Some(2));
        assert_eq!(opts.html_font_format, HtmlFontFormat::Woff2);
        assert!(opts.toc);
    }

    #[test]
    fn pdf_microtype_modes_reach_the_renderer_options() {
        for (mode, protrusion, expansion) in [
            ("off", false, false),
            ("expansion", false, true),
            ("protrusion", true, true),
            ("all", true, true),
            ("full", true, true),
            ("protrusion-only", true, false),
            (" Protrusion-Only ", true, false),
        ] {
            let args = parse_json(&format!("{{\"microtype\":\"{mode}\"}}")).unwrap();
            let (opts, _) = pdf_options(&args).unwrap();
            assert_eq!(opts.microtype.protrusion, protrusion);
            assert_eq!(opts.microtype.max_expansion_per_mille > 0, expansion);
        }
        let budget = parse_json(r#"{"microtype":"full","microtypeExpansion":25}"#).unwrap();
        let (opts, _) = pdf_options(&budget).unwrap();
        assert_eq!(opts.microtype.max_expansion_per_mille, 25);
        assert!(opts.microtype.protrusion);
        for invalid in [r#"{"microtype":"both"}"#, r#"{"microtypeExpansion":51}"#] {
            assert!(
                pdf_options(&parse_json(invalid).unwrap()).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn smart_punctuation_is_applied_after_parsing_only_on_request() {
        let source = "\"Quote\"---and `\"code\"`...";
        let (plain, _) = parse_render_source(source, None, &parse_json("{}").unwrap());
        assert_eq!(plain, crate::parse_markdown(source));
        let args = parse_json(r#"{"smartPunctuation":true}"#).unwrap();
        let (smart, _) = parse_render_source(source, None, &args);
        let mut expected = crate::parse_markdown(source);
        crate::smarten_punctuation(&mut expected);
        assert_eq!(smart, expected);
        assert_ne!(smart, plain);
    }

    #[test]
    fn interactive_html_refuses_smart_punctuation() {
        let both = parse_json(r#"{"interactiveHtml":true,"smartPunctuation":true}"#).unwrap();
        assert!(interactive_without_smart_punctuation(&both).is_err());
        for one in [
            r#"{"interactiveHtml":true}"#,
            r#"{"smartPunctuation":true}"#,
            r#"{"interactiveHtml":true,"smartPunctuation":false}"#,
        ] {
            assert!(interactive_without_smart_punctuation(&parse_json(one).unwrap()).is_ok());
        }
    }

    #[test]
    fn ragged_right_reaches_the_renderer_options() {
        let (opts, _) = pdf_options(&parse_json("{}").unwrap()).unwrap();
        assert!(!opts.ragged_right, "justified by default");
        let (opts, _) = pdf_options(&parse_json(r#"{"raggedRight":true}"#).unwrap()).unwrap();
        assert!(opts.ragged_right);
    }

    #[test]
    fn strict_pdfa_cannot_silently_render_non_archival_pdf() {
        assert!(pdf_options(&parse_json(r#"{"pdfAStrict":true}"#).unwrap()).is_err());
        assert!(pdf_options(&parse_json(r#"{"pdfAStrict":true,"pdfA":"off"}"#).unwrap()).is_err());
        let (_, settings) =
            pdf_options(&parse_json(r#"{"pdfAStrict":true,"pdfA":"2b"}"#).unwrap()).unwrap();
        assert_eq!(settings, PdfASettings::a2b_strict());
    }
}
